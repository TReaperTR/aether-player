use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    canvas, div, img, linear_color_stop, linear_gradient, point, prelude::*, px, rgb, rgba,
    AnyElement, Bounds, Context, ElementId, ExternalPaths, FontWeight, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ObjectFit, PathBuilder, Pixels, Rgba, ScrollEvent, SharedString,
    Stateful, Window,
};

use crate::api::stremio::{metahub_background_url, metahub_poster_url, MetaSummary};
use crate::app::{
    AetherApp, AiSubSource, FirstRunBootstrapState, PlayerSettingsPage, SleepTimerMode,
    SubStudioTab, VideoZoomMode, XrayTab,
};
use crate::core::library::SceneBookmark;
use crate::core::runtime_bootstrap::RuntimeComponent;
use crate::core::stream_ranker::{RankedStream, Resolution, SpeedTier};
use crate::core::subtitles::{active_skip_segment, SubtitleCandidate};
use crate::core::translate::decode_html_entities;
use crate::player::mpv_ffi::{chapter_at_time, LivePlaybackTelemetry, MpvChapter, ScreenshotMode};
use crate::player::{ShaderProfile, SubStylePreset};
use crate::ui::theme::ThemeTokens;
use crate::ui::{format_runtime_tr, icon_bookmark, sanitize_synopsis_source, truncate_words};

// ============================================================================
// TIMESTAMP & METADATA FORMATTING HELPERS
// ============================================================================

/// Formats playback seconds cleanly as `HH:MM:SS` (when `force_hours` or `>= 1h`) or `MM:SS`.
pub fn format_cinema_timestamp(secs: f64, force_hours: bool) -> String {
    if !secs.is_finite() || secs <= 0.0 {
        return if force_hours {
            "00:00:00".to_string()
        } else {
            "00:00".to_string()
        };
    }
    let total = secs.floor() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if force_hours || h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

fn friendly_video_codec(raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim();
    if raw.is_empty() {
        return None;
    }
    let lower = raw.to_ascii_lowercase();
    let mapped = if lower.contains("hevc")
        || lower.contains("h265")
        || lower.contains("h.265")
        || lower.contains("x265")
    {
        "HEVC"
    } else if lower.contains("h264")
        || lower.contains("h.264")
        || lower.contains("avc")
        || lower.contains("x264")
    {
        "H.264"
    } else if lower.contains("av1") || lower.contains("av01") {
        "AV1"
    } else if lower.contains("vp9") {
        "VP9"
    } else if lower.contains("mpeg2") {
        "MPEG-2"
    } else if lower.contains("passthrough")
        || lower.contains("wrapped_avframe")
        || lower.contains("rawvideo")
    {
        "LIBMPV"
    } else {
        return Some(truncate_words(&raw.to_uppercase(), 12));
    };
    Some(mapped.to_string())
}

fn friendly_audio_codec(raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim();
    if raw.is_empty() {
        return None;
    }
    let lower = raw.to_ascii_lowercase();
    let mapped = if lower.contains("truehd") {
        "TrueHD"
    } else if lower.contains("eac3") || lower.contains("e-ac-3") || lower.contains("ec-3") {
        "EAC3"
    } else if lower.contains("ac3") || lower.contains("ac-3") || lower.contains("a/52") {
        "AC3"
    } else if lower.contains("dts") || lower.contains("dca") {
        "DTS"
    } else if lower.contains("aac") {
        "AAC"
    } else if lower.contains("opus") {
        "OPUS"
    } else if lower.contains("flac") {
        "FLAC"
    } else {
        return Some(truncate_words(&raw.to_uppercase(), 10));
    };
    Some(mapped.to_string())
}

fn resolution_tag(width: i64, height: i64) -> Option<String> {
    if width >= 3000 || height >= 1600 {
        Some("4K".to_string())
    } else if width >= 1800 || height >= 1000 {
        Some("1080p".to_string())
    } else if width >= 1100 || height >= 680 {
        Some("720p".to_string())
    } else if height > 0 {
        Some(format!("{height}p"))
    } else {
        None
    }
}

fn format_speed_label(speed: f64) -> String {
    match (speed * 100.0).round() as i32 {
        75 => "0.75x".to_string(),
        100 => "1.0x".to_string(),
        125 => "1.25x".to_string(),
        150 => "1.5x".to_string(),
        200 => "2.0x".to_string(),
        _ => format!("{speed:.2}x"),
    }
}

fn format_audio_delay_label(delay_secs: f64) -> String {
    let ms = if delay_secs.is_finite() {
        (delay_secs * 1000.0).round() as i64
    } else {
        0
    };
    if ms == 0 {
        "0 ms".to_string()
    } else {
        format!("{ms:+} ms")
    }
}

fn format_settings_audio_summary(base: String, night_mode: bool, audio_delay: f64) -> String {
    let mut summary = base;
    if night_mode {
        summary.push_str(" · Gece");
    }
    if audio_delay.is_finite() && audio_delay.abs() >= 0.005 {
        let ms = (audio_delay * 1000.0).round() as i64;
        if ms != 0 {
            summary.push_str(&format!(" · {ms:+}ms"));
        }
    }
    summary
}

fn format_seek_hover_label(
    chapters: &[MpvChapter],
    bookmarks: &[SceneBookmark],
    duration: f64,
    preview_secs: f64,
    force_hours: bool,
) -> (String, bool) {
    let ts = format_cinema_timestamp(preview_secs, force_hours);
    if duration.is_finite() && duration > 0.0 && !bookmarks.is_empty() {
        let tolerance = duration * 0.015;
        let nearest = bookmarks
            .iter()
            .filter_map(|bm| {
                let dist = (bm.position_sec - preview_secs).abs();
                if dist.is_finite() && dist <= tolerance {
                    Some((dist, bm))
                } else {
                    None
                }
            })
            .min_by(|(a, _), (b, _)| a.total_cmp(b));
        if let Some((_, bm)) = nearest {
            let decoded = decode_html_entities(bm.label.trim());
            let title = decoded.trim();
            if !title.is_empty() {
                return (format!("{ts} · {title}"), true);
            }
            return (format!("{ts} · Sahne İşareti"), true);
        }
    }
    if let Some((_, ch)) = chapter_at_time(chapters, preview_secs) {
        let decoded = decode_html_entities(ch.title.trim());
        let title = decoded.trim();
        if !title.is_empty() {
            return (format!("{ts} · {title}"), true);
        }
    }
    (ts, false)
}

fn format_telemetry_speed_bps(bps: f64) -> String {
    if !bps.is_finite() || bps <= 0.0 {
        return "0 KB/s".to_string();
    }
    if bps >= 1_000_000.0 {
        format!("{:.1} MB/s", bps / 1_000_000.0)
    } else {
        format!("{:.0} KB/s", bps / 1_000.0)
    }
}

fn format_telemetry_bitrate_bps(bps: f64) -> Option<String> {
    if !bps.is_finite() || bps < 10_000.0 {
        return None;
    }
    if bps >= 1_000_000.0 {
        Some(format!("{:.1} Mbps", bps / 1_000_000.0))
    } else {
        Some(format!("{:.0} Kbps", bps / 1_000.0))
    }
}

fn format_audio_channels_label(channels: u32) -> Option<String> {
    match channels {
        0 => None,
        1 => Some("1.0".to_string()),
        2 => Some("2.0".to_string()),
        6 => Some("5.1".to_string()),
        8 => Some("7.1".to_string()),
        n => Some(format!("{n} kanal")),
    }
}

fn format_telemetry_color_space(lt: &LivePlaybackTelemetry) -> String {
    let prim = lt.video_primaries.trim();
    let gamma = lt.video_gamma.trim();
    match (prim.is_empty(), gamma.is_empty()) {
        (false, false) => format!("{prim} / {gamma}"),
        (false, true) => prim.to_string(),
        (true, false) => gamma.to_string(),
        (true, true) => "\u{2014}".to_string(),
    }
}

fn icon_fast_forward(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut t1 = PathBuilder::fill();
            t1.move_to(pt(0.12, 0.22));
            t1.line_to(pt(0.50, 0.50));
            t1.line_to(pt(0.12, 0.78));
            t1.close();
            if let Ok(path) = t1.build() {
                window.paint_path(path, color);
            }

            let mut t2 = PathBuilder::fill();
            t2.move_to(pt(0.50, 0.22));
            t2.line_to(pt(0.88, 0.50));
            t2.line_to(pt(0.50, 0.78));
            t2.close();
            if let Ok(path) = t2.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

// ============================================================================
// CRISP GPU-VECTOR ICONS (ZERO UNICODE EMOJIS)
// ============================================================================

fn cinema_icon_btn(
    id: impl Into<ElementId>,
    sz: Pixels,
    active: bool,
    icon: AnyElement,
) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .w(sz)
        .h(sz)
        .rounded_full()
        .bg(if active {
            rgba(0xffffff1f)
        } else {
            rgba(0x00000000)
        })
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| {
            s.bg(if active {
                rgba(0xffffff29)
            } else {
                rgba(0xffffff1f)
            })
        })
        .child(icon)
}

fn icon_back_chevron(sz: Pixels, color: Rgba) -> AnyElement {
    icon_chevron_left(sz, color)
}

fn icon_chevron_left(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut pb = PathBuilder::stroke(px(1.9));
            pb.move_to(pt(0.64, 0.20));
            pb.line_to(pt(0.32, 0.50));
            pb.line_to(pt(0.64, 0.80));
            if let Ok(path) = pb.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

fn icon_chevron_right(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut pb = PathBuilder::stroke(px(1.8));
            pb.move_to(pt(0.36, 0.20));
            pb.line_to(pt(0.68, 0.50));
            pb.line_to(pt(0.36, 0.80));
            if let Ok(path) = pb.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

fn icon_check(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut pb = PathBuilder::stroke(px(1.9));
            pb.move_to(pt(0.18, 0.52));
            pb.line_to(pt(0.41, 0.74));
            pb.line_to(pt(0.82, 0.28));
            if let Ok(path) = pb.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

fn icon_close(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut d1 = PathBuilder::stroke(px(1.6));
            d1.move_to(pt(0.24, 0.24));
            d1.line_to(pt(0.76, 0.76));
            if let Ok(path) = d1.build() {
                window.paint_path(path, color);
            }

            let mut d2 = PathBuilder::stroke(px(1.6));
            d2.move_to(pt(0.76, 0.24));
            d2.line_to(pt(0.24, 0.76));
            if let Ok(path) = d2.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

fn icon_play(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut pb = PathBuilder::fill();
            pb.move_to(pt(0.28, 0.16));
            pb.line_to(pt(0.84, 0.50));
            pb.line_to(pt(0.28, 0.84));
            pb.close();
            if let Ok(path) = pb.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

fn icon_pause(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut left_bar = PathBuilder::fill();
            left_bar.move_to(pt(0.22, 0.18));
            left_bar.line_to(pt(0.42, 0.18));
            left_bar.line_to(pt(0.42, 0.82));
            left_bar.line_to(pt(0.22, 0.82));
            left_bar.close();
            if let Ok(path) = left_bar.build() {
                window.paint_path(path, color);
            }

            let mut right_bar = PathBuilder::fill();
            right_bar.move_to(pt(0.58, 0.18));
            right_bar.line_to(pt(0.78, 0.18));
            right_bar.line_to(pt(0.78, 0.82));
            right_bar.line_to(pt(0.58, 0.82));
            right_bar.close();
            if let Ok(path) = right_bar.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

fn paint_vector_ten_glyph(
    pt: impl Fn(f32, f32) -> gpui::Point<Pixels>,
    window: &mut Window,
    color: Rgba,
) {
    // Digit '1'
    let mut one = PathBuilder::stroke(px(1.35));
    one.move_to(pt(0.35, 0.49));
    one.line_to(pt(0.40, 0.45));
    one.line_to(pt(0.40, 0.68));
    if let Ok(path) = one.build() {
        window.paint_path(path, color);
    }

    // Digit '0' (crisp compact oval)
    let mut zero = PathBuilder::stroke(px(1.35));
    zero.move_to(pt(0.58, 0.45));
    zero.curve_to(pt(0.66, 0.565), pt(0.66, 0.45));
    zero.curve_to(pt(0.58, 0.68), pt(0.66, 0.68));
    zero.curve_to(pt(0.50, 0.565), pt(0.50, 0.68));
    zero.curve_to(pt(0.58, 0.45), pt(0.50, 0.45));
    if let Ok(path) = zero.build() {
        window.paint_path(path, color);
    }
}

fn icon_skip_back_10(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            // Open circular arc wrapping clockwise from top-left around right/bottom/left
            let mut arc = PathBuilder::stroke(px(1.5));
            arc.move_to(pt(0.34, 0.24));
            arc.curve_to(pt(0.50, 0.19), pt(0.41, 0.19));
            arc.curve_to(pt(0.84, 0.54), pt(0.84, 0.19));
            arc.curve_to(pt(0.50, 0.88), pt(0.84, 0.88));
            arc.curve_to(pt(0.16, 0.54), pt(0.16, 0.88));
            arc.curve_to(pt(0.22, 0.36), pt(0.16, 0.43));
            if let Ok(path) = arc.build() {
                window.paint_path(path, color);
            }

            // Counter-clockwise arrowhead at top-left
            let mut head = PathBuilder::stroke(px(1.5));
            head.move_to(pt(0.45, 0.12));
            head.line_to(pt(0.32, 0.24));
            head.line_to(pt(0.46, 0.34));
            if let Ok(path) = head.build() {
                window.paint_path(path, color);
            }

            paint_vector_ten_glyph(pt, window, color);
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

fn icon_skip_fwd_10(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            // Open circular arc wrapping counter-clockwise from top-right around left/bottom/right
            let mut arc = PathBuilder::stroke(px(1.5));
            arc.move_to(pt(0.66, 0.24));
            arc.curve_to(pt(0.50, 0.19), pt(0.59, 0.19));
            arc.curve_to(pt(0.16, 0.54), pt(0.16, 0.19));
            arc.curve_to(pt(0.50, 0.88), pt(0.16, 0.88));
            arc.curve_to(pt(0.84, 0.54), pt(0.84, 0.88));
            arc.curve_to(pt(0.78, 0.36), pt(0.84, 0.43));
            if let Ok(path) = arc.build() {
                window.paint_path(path, color);
            }

            // Clockwise arrowhead at top-right
            let mut head = PathBuilder::stroke(px(1.5));
            head.move_to(pt(0.55, 0.12));
            head.line_to(pt(0.68, 0.24));
            head.line_to(pt(0.54, 0.34));
            if let Ok(path) = head.build() {
                window.paint_path(path, color);
            }

            paint_vector_ten_glyph(pt, window, color);
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

fn icon_episodes_list(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            // Leading small play triangle for active episode + two dots below
            let mut tri = PathBuilder::fill();
            tri.move_to(pt(0.14, 0.20));
            tri.line_to(pt(0.26, 0.28));
            tri.line_to(pt(0.14, 0.36));
            tri.close();
            if let Ok(path) = tri.build() {
                window.paint_path(path, color);
            }

            for ny in [0.52_f32, 0.74_f32] {
                let mut dot = PathBuilder::stroke(px(2.0));
                dot.move_to(pt(0.16, ny));
                dot.line_to(pt(0.22, ny));
                if let Ok(path) = dot.build() {
                    window.paint_path(path, color);
                }
            }

            for ny in [0.28_f32, 0.52_f32, 0.74_f32] {
                let mut line = PathBuilder::stroke(px(1.7));
                line.move_to(pt(0.35, ny));
                line.line_to(pt(0.86, ny));
                if let Ok(path) = line.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

fn icon_settings_gear(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            // Outer ring
            let mut outer = PathBuilder::stroke(px(1.65));
            outer.move_to(pt(0.50, 0.22));
            outer.curve_to(pt(0.78, 0.50), pt(0.78, 0.22));
            outer.curve_to(pt(0.50, 0.78), pt(0.78, 0.78));
            outer.curve_to(pt(0.22, 0.50), pt(0.22, 0.78));
            outer.curve_to(pt(0.50, 0.22), pt(0.22, 0.22));
            if let Ok(path) = outer.build() {
                window.paint_path(path, color);
            }

            // Inner hub ring
            let mut inner = PathBuilder::stroke(px(1.4));
            inner.move_to(pt(0.50, 0.37));
            inner.curve_to(pt(0.63, 0.50), pt(0.63, 0.37));
            inner.curve_to(pt(0.50, 0.63), pt(0.63, 0.63));
            inner.curve_to(pt(0.37, 0.50), pt(0.37, 0.63));
            inner.curve_to(pt(0.50, 0.37), pt(0.37, 0.37));
            if let Ok(path) = inner.build() {
                window.paint_path(path, color);
            }

            // 8 symmetric radial gear teeth
            for step in 0..8 {
                let angle = (step as f32) * std::f32::consts::FRAC_PI_4;
                let (sin_a, cos_a) = angle.sin_cos();
                let mut tooth = PathBuilder::stroke(px(2.1));
                tooth.move_to(pt(0.50 + cos_a * 0.29, 0.50 + sin_a * 0.29));
                tooth.line_to(pt(0.50 + cos_a * 0.42, 0.50 + sin_a * 0.42));
                if let Ok(path) = tooth.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

fn icon_speaker(sz: Pixels, color: Rgba, muted: bool, volume: f64) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            // Speaker body + cone
            let mut cone = PathBuilder::fill();
            cone.move_to(pt(0.14, 0.38));
            cone.line_to(pt(0.32, 0.38));
            cone.line_to(pt(0.54, 0.20));
            cone.line_to(pt(0.54, 0.80));
            cone.line_to(pt(0.32, 0.62));
            cone.line_to(pt(0.14, 0.62));
            cone.close();
            if let Ok(path) = cone.build() {
                window.paint_path(path, color);
            }

            if muted || volume <= 0.5 {
                let mut slash1 = PathBuilder::stroke(px(1.7));
                slash1.move_to(pt(0.66, 0.36));
                slash1.line_to(pt(0.90, 0.64));
                if let Ok(path) = slash1.build() {
                    window.paint_path(path, color);
                }
                let mut slash2 = PathBuilder::stroke(px(1.7));
                slash2.move_to(pt(0.90, 0.36));
                slash2.line_to(pt(0.66, 0.64));
                if let Ok(path) = slash2.build() {
                    window.paint_path(path, color);
                }
            } else {
                let mut arc1 = PathBuilder::stroke(px(1.6));
                arc1.move_to(pt(0.65, 0.36));
                arc1.curve_to(pt(0.65, 0.64), pt(0.77, 0.50));
                if let Ok(path) = arc1.build() {
                    window.paint_path(path, color);
                }
                if volume > 45.0 {
                    let mut arc2 = PathBuilder::stroke(px(1.6));
                    arc2.move_to(pt(0.76, 0.24));
                    arc2.curve_to(pt(0.76, 0.76), pt(0.95, 0.50));
                    if let Ok(path) = arc2.build() {
                        window.paint_path(path, color);
                    }
                }
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

fn icon_fullscreen(sz: Pixels, color: Rgba, is_fullscreen: bool) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let corners: [[(f32, f32); 3]; 4] = if !is_fullscreen {
                [
                    [(0.18, 0.38), (0.18, 0.18), (0.38, 0.18)],
                    [(0.62, 0.18), (0.82, 0.18), (0.82, 0.38)],
                    [(0.82, 0.62), (0.82, 0.82), (0.62, 0.82)],
                    [(0.38, 0.82), (0.18, 0.82), (0.18, 0.62)],
                ]
            } else {
                [
                    [(0.18, 0.38), (0.38, 0.38), (0.38, 0.18)],
                    [(0.62, 0.18), (0.62, 0.38), (0.82, 0.38)],
                    [(0.82, 0.62), (0.62, 0.62), (0.62, 0.82)],
                    [(0.38, 0.82), (0.38, 0.62), (0.18, 0.62)],
                ]
            };

            for pts in corners {
                let mut pb = PathBuilder::stroke(px(1.7));
                pb.move_to(pt(pts[0].0, pts[0].1));
                pb.line_to(pt(pts[1].0, pts[1].1));
                pb.line_to(pt(pts[2].0, pts[2].1));
                if let Ok(path) = pb.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

fn icon_subtitles(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut frame = PathBuilder::stroke(px(1.5));
            frame.move_to(pt(0.12, 0.22));
            frame.line_to(pt(0.88, 0.22));
            frame.line_to(pt(0.88, 0.78));
            frame.line_to(pt(0.12, 0.78));
            frame.close();
            if let Ok(path) = frame.build() {
                window.paint_path(path, color);
            }

            let mut line1 = PathBuilder::stroke(px(1.6));
            line1.move_to(pt(0.24, 0.54));
            line1.line_to(pt(0.56, 0.54));
            if let Ok(path) = line1.build() {
                window.paint_path(path, color);
            }

            let mut line2 = PathBuilder::stroke(px(1.6));
            line2.move_to(pt(0.64, 0.54));
            line2.line_to(pt(0.76, 0.54));
            if let Ok(path) = line2.build() {
                window.paint_path(path, color);
            }

            let mut line3 = PathBuilder::stroke(px(1.6));
            line3.move_to(pt(0.24, 0.67));
            line3.line_to(pt(0.74, 0.67));
            if let Ok(path) = line3.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

fn icon_skip_forward(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut tri = PathBuilder::fill();
            tri.move_to(pt(0.18, 0.20));
            tri.line_to(pt(0.66, 0.50));
            tri.line_to(pt(0.18, 0.80));
            tri.close();
            if let Ok(path) = tri.build() {
                window.paint_path(path, color);
            }

            let mut bar = PathBuilder::fill();
            bar.move_to(pt(0.72, 0.22));
            bar.line_to(pt(0.86, 0.22));
            bar.line_to(pt(0.86, 0.78));
            bar.line_to(pt(0.72, 0.78));
            bar.close();
            if let Ok(path) = bar.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

fn icon_pin(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut head = PathBuilder::stroke(px(1.5));
            head.move_to(pt(0.28, 0.20));
            head.line_to(pt(0.72, 0.20));
            if let Ok(path) = head.build() {
                window.paint_path(path, color);
            }

            let mut body = PathBuilder::stroke(px(1.4));
            body.move_to(pt(0.36, 0.20));
            body.line_to(pt(0.30, 0.56));
            body.line_to(pt(0.70, 0.56));
            body.line_to(pt(0.64, 0.20));
            if let Ok(path) = body.build() {
                window.paint_path(path, color);
            }

            let mut needle = PathBuilder::stroke(px(1.5));
            needle.move_to(pt(0.50, 0.56));
            needle.line_to(pt(0.50, 0.86));
            if let Ok(path) = needle.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

/// Crisp vector refresh icon (zero Unicode emojis).
fn icon_refresh(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut arc = PathBuilder::stroke(px(1.55));
            arc.move_to(pt(0.78, 0.34));
            arc.curve_to(pt(0.50, 0.18), pt(0.68, 0.18));
            arc.curve_to(pt(0.18, 0.50), pt(0.18, 0.18));
            arc.curve_to(pt(0.50, 0.82), pt(0.18, 0.82));
            arc.curve_to(pt(0.79, 0.62), pt(0.76, 0.82));
            if let Ok(path) = arc.build() {
                window.paint_path(path, color);
            }

            let mut head = PathBuilder::stroke(px(1.55));
            head.move_to(pt(0.78, 0.17));
            head.line_to(pt(0.78, 0.36));
            head.line_to(pt(0.59, 0.36));
            if let Ok(path) = head.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

/// Crisp vector Picture-in-Picture icon (outer window + inset mini-window, zero Unicode emojis).
fn icon_pip(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut frame = PathBuilder::stroke(px(1.5));
            frame.move_to(pt(0.12, 0.20));
            frame.line_to(pt(0.88, 0.20));
            frame.line_to(pt(0.88, 0.80));
            frame.line_to(pt(0.12, 0.80));
            frame.close();
            if let Ok(path) = frame.build() {
                window.paint_path(path, color);
            }

            let mut inset = PathBuilder::fill();
            inset.move_to(pt(0.47, 0.48));
            inset.line_to(pt(0.80, 0.48));
            inset.line_to(pt(0.80, 0.72));
            inset.line_to(pt(0.47, 0.72));
            inset.close();
            if let Ok(path) = inset.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

/// Minimal frosted tooltip view for icon-only cinema controls.
struct CinemaTooltipView(SharedString);

impl gpui::Render for CinemaTooltipView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.5))
            .py(px(4.5))
            .rounded(px(7.0))
            .bg(rgba(0x111319f2))
            .border_1()
            .border_color(rgba(0xffffff1a))
            .text_size(px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(0xf5f5f7))
            .child(self.0.clone())
    }
}

#[derive(Clone, Copy, Default)]
struct PipPointerState {
    down_pos: Option<(f32, f32)>,
    dragged: bool,
    first_click_toggled_pause: bool,
}

thread_local! {
    static PIP_POINTER_STATE: Cell<PipPointerState> = const {
        Cell::new(PipPointerState {
            down_pos: None,
            dragged: false,
            first_click_toggled_pause: false,
        })
    };
    static SLEEP_TIMER_SUBPAGE_OPEN: Cell<bool> = const { Cell::new(false) };
}

fn reset_pip_pointer_state() {
    PIP_POINTER_STATE.with(|s| {
        s.set(PipPointerState::default());
    });
}

fn sleep_timer_subpage_open() -> bool {
    SLEEP_TIMER_SUBPAGE_OPEN.with(|c| c.get())
}

fn set_sleep_timer_subpage_open(open: bool) {
    SLEEP_TIMER_SUBPAGE_OPEN.with(|c| c.set(open));
}

pub(crate) const SUB_FPS_PRESETS: &[(&str, f64, f64)] = &[
    ("25 -> 23.976", 25.0, 23.976),
    ("23.976 -> 25", 23.976, 25.0),
    ("24 -> 23.976", 24.0, 23.976),
    ("23.976 -> 24", 23.976, 24.0),
];

/// Returns true when the active subtitle comes from a manual local file (label or episode pref).
pub(crate) fn is_active_subtitle_manual_local(app: &AetherApp) -> bool {
    let label_is_local = app
        .sub_active_source_label
        .as_deref()
        .map(|s| s.trim_start().starts_with("Yerel"))
        .unwrap_or(false);
    let pref_is_local = app
        .current_sub_episode_key()
        .and_then(|k| app.sub_prefs.get(&k))
        .and_then(|p| p.manual_vtt_path.as_ref())
        .is_some();
    label_is_local || pref_is_local
}

/// Returns true when an active external/AI/manual subtitle can be exported as `.srt`.
pub(crate) fn can_export_active_subtitle(app: &AetherApp) -> bool {
    !app.active_sub_raw_cues.is_empty() || app.active_sub_vtt_path.is_some()
}

/// Collapses multi-line subtitle cue text into a clean 1-line preview string.
pub(crate) fn sanitize_cue_preview_line(raw: &str) -> String {
    let decoded = decode_html_entities(raw);
    let mut parts = Vec::new();
    for line in decoded.lines() {
        let cleaned = line.trim();
        if !cleaned.is_empty() {
            parts.push(cleaned);
        }
    }
    let joined = parts.join(" · ");
    let collapsed = joined.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        "(Boş satır)".to_string()
    } else {
        collapsed
    }
}

/// Formats the live Sleep Timer status badge for the Gear (`Ayarlar`) drawer.
fn format_sleep_timer_badge(mode: SleepTimerMode, remaining_secs: Option<u64>) -> String {
    match mode {
        SleepTimerMode::Off => "Kapalı".to_string(),
        SleepTimerMode::EndOfEpisode => match remaining_secs {
            Some(secs) if secs > 0 => format!(
                "Bölüm Sonu · {}",
                format_cinema_timestamp(secs as f64, secs >= 3600)
            ),
            _ => "Bölüm Sonu".to_string(),
        },
        SleepTimerMode::Minutes(m) => match remaining_secs {
            Some(secs) => format_cinema_timestamp(secs as f64, secs >= 3600),
            None => format!("{m} dk"),
        },
    }
}

/// Quiet 6px semantic dot color for a stream's `SpeedTier` matching `detail.rs`:
/// - `InstantHttp | Jet` -> emerald/green (`t.status_ok`)
/// - `Fast | Moderate` -> soft muted neutral (`t.text_secondary` softened)
/// - `Slow` -> calm amber (`t.status_warn`)
/// - `Unknown` -> `None`
fn speed_tier_dot_color(tier: SpeedTier, t: &ThemeTokens) -> Option<Rgba> {
    match tier {
        SpeedTier::InstantHttp | SpeedTier::Jet => Some(t.status_ok),
        SpeedTier::Fast | SpeedTier::Moderate => Some(t.text_secondary.alpha(0.70)),
        SpeedTier::Slow => Some(t.status_warn),
        SpeedTier::Unknown => None,
    }
}

/// Compact `SpeedTier` chip label used in the Recovery Overlay (`Anında HTTP` / `Jet` / `Hızlı` / `Orta` / `Yavaş`).
fn speed_tier_chip_label(tier: SpeedTier) -> Option<&'static str> {
    match tier {
        SpeedTier::InstantHttp => Some("Anında HTTP"),
        SpeedTier::Jet => Some("Jet"),
        SpeedTier::Fast => Some("Hızlı"),
        SpeedTier::Moderate => Some("Orta"),
        SpeedTier::Slow => Some("Yavaş"),
        SpeedTier::Unknown => None,
    }
}

/// Formats a ranked stream for the Recovery Overlay row into `(quality_badge, speed_chip, summary_line)`.
/// Keeps seeders, size, audio/codec tags, and addon name concise without duplicating seed counts.
fn format_recovery_stream_row_parts(ranked: &RankedStream) -> (String, Option<&'static str>, String) {
    let m = &ranked.meta;
    let quality = if m.resolution != Resolution::Unknown {
        m.resolution.label().to_string()
    } else {
        "SD".to_string()
    };
    let speed_chip = speed_tier_chip_label(m.speed_tier);

    let mut parts: Vec<String> = Vec::new();
    if m.is_cached {
        if let Some(ref prov) = m.debrid_provider {
            parts.push(format!("{prov} Anında"));
        } else if m.speed_tier != SpeedTier::InstantHttp {
            parts.push("Anında".to_string());
        }
    } else if let Some(seeders) = m.seeders {
        parts.push(format!("{seeders} seed"));
    }
    if let Some(ref sz) = m.size_label {
        let trimmed = sz.trim();
        if !trimmed.is_empty() {
            parts.push(trimmed.to_string());
        }
    }
    if m.is_dv {
        parts.push("DV".to_string());
    } else if m.is_hdr10_plus {
        parts.push("HDR10+".to_string());
    } else if m.is_hdr {
        parts.push("HDR".to_string());
    }
    if let Some(ref audio) = m.audio_label {
        let trimmed = audio.trim();
        if !trimmed.is_empty() {
            parts.push(trimmed.to_string());
        }
    } else if m.is_atmos {
        parts.push("Atmos".to_string());
    } else if m.is_truehd {
        parts.push("TrueHD".to_string());
    } else if m.is_ddp {
        parts.push("DD+".to_string());
    } else if m.is_surround {
        parts.push("5.1".to_string());
    }
    if m.has_tr {
        parts.push("TR".to_string());
    } else if m.is_multi && !m.is_foreign_primary {
        parts.push("Multi".to_string());
    }
    let addon = m.addon_name.trim();
    if !addon.is_empty() {
        parts.push(addon.to_string());
    }
    let summary = if parts.is_empty() {
        let fallback = m.release_title.trim();
        if fallback.is_empty() {
            "Akış Kaynağı".to_string()
        } else {
            truncate_words(fallback, 52)
        }
    } else {
        parts.join(" · ")
    };

    (quality, speed_chip, summary)
}

/// Builds a concise 1-line live source telemetry string and `2px` hairline progress ratio
/// for the State A Calm Floating Connecting Strip (e.g. `1080p · Jet · 532 seed · Bağlanıyor (1/5)`).
fn format_connecting_telemetry_parts(
    stream: Option<&RankedStream>,
    failover_active: bool,
    failover_switching: bool,
    failover_index: usize,
    failover_total: usize,
    failover_label: Option<&str>,
    buffering: bool,
    cache_pct: i64,
    streams_loading: bool,
    playing_trailer: bool,
    trailer_label: Option<&str>,
) -> (String, f32) {
    let pct = cache_pct.clamp(0, 100);
    if playing_trailer {
        let mut parts: Vec<String> = Vec::new();
        if let Some(lbl) = trailer_label.map(str::trim).filter(|s| !s.is_empty()) {
            parts.push(truncate_words(lbl, 36));
        }
        if buffering && pct > 0 {
            parts.push(format!("Fragman hazırlanıyor · %{pct}"));
            return (parts.join(" · "), (pct as f32 / 100.0).clamp(0.14, 0.96));
        }
        parts.push("Fragman bağlanıyor".to_string());
        return (parts.join(" · "), 0.36);
    }

    let mut parts: Vec<String> = Vec::new();
    if let Some(st) = stream {
        if st.meta.resolution != Resolution::Unknown {
            parts.push(st.meta.resolution.label().to_string());
        }
        if let Some(speed_tag) = st.meta.speed_tag_tr() {
            parts.push(speed_tag);
        } else if st.meta.is_cached {
            let label = st
                .meta
                .debrid_provider
                .as_deref()
                .map(|p| format!("{p} Anında"))
                .unwrap_or_else(|| "Anında".to_string());
            parts.push(label);
        } else if let Some(seeders) = st.meta.seeders {
            parts.push(format!("{seeders} seed"));
        }
    } else if let Some(lbl) = failover_label.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(truncate_words(lbl, 40));
    }

    let attempt = failover_index + 1;
    let status = if streams_loading {
        "Kaynaklar taranıyor".to_string()
    } else if buffering && pct > 0 {
        if failover_total > 0 {
            format!("Önbellek %{pct} ({attempt}/{failover_total})")
        } else {
            format!("Önbellek %{pct}")
        }
    } else if failover_switching && failover_total > 0 {
        format!("Sonraki kaynak deneniyor ({attempt}/{failover_total})")
    } else if (failover_active || failover_total > 0) && failover_total > 0 {
        format!("Bağlanıyor ({attempt}/{failover_total})")
    } else {
        "Bağlanıyor".to_string()
    };
    parts.push(status);

    let progress = if buffering && pct > 0 {
        (pct as f32 / 100.0).clamp(0.14, 0.96)
    } else if failover_total > 0 {
        (attempt as f32 / failover_total as f32).clamp(0.18, 0.94)
    } else if streams_loading {
        0.26
    } else {
        0.38
    };

    (parts.join(" · "), progress)
}

/// Returns up to 12 Turkish + 6 English online subtitle candidates sorted cleanly
/// (non-forced first, highest match score first, highest downloads first), preserving
/// each candidate's original index in `candidates`.
pub(crate) fn select_visible_subtitle_candidates(
    candidates: &[SubtitleCandidate],
) -> Vec<(usize, &SubtitleCandidate)> {
    let is_tr = |c: &SubtitleCandidate| {
        c.lang_code.eq_ignore_ascii_case("tr") || c.lang_code.eq_ignore_ascii_case("tur")
    };
    let is_en = |c: &SubtitleCandidate| {
        c.lang_code.eq_ignore_ascii_case("en") || c.lang_code.eq_ignore_ascii_case("eng")
    };

    let sort_bucket = |bucket: &mut Vec<(usize, &SubtitleCandidate)>| {
        bucket.sort_by(|(idx_a, a), (idx_b, b)| {
            a.is_forced
                .cmp(&b.is_forced)
                .then_with(|| b.match_score.cmp(&a.match_score))
                .then_with(|| b.downloads.cmp(&a.downloads))
                .then_with(|| idx_a.cmp(idx_b))
        });
    };

    let mut tr_list: Vec<(usize, &SubtitleCandidate)> = candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| is_tr(c))
        .collect();
    let mut en_list: Vec<(usize, &SubtitleCandidate)> = candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| is_en(c))
        .collect();

    sort_bucket(&mut tr_list);
    sort_bucket(&mut en_list);
    tr_list.truncate(12);
    en_list.truncate(6);

    let mut out = Vec::with_capacity(tr_list.len() + en_list.len());
    out.extend(tr_list);
    out.extend(en_list);

    if out.is_empty() && !candidates.is_empty() {
        let mut other: Vec<(usize, &SubtitleCandidate)> =
            candidates.iter().enumerate().collect();
        sort_bucket(&mut other);
        other.truncate(6);
        out.extend(other);
    }

    out
}

/// Formats the center reset pill of the Inline Instant Sync Bar (`Sıfırla (0.0s)` / `Sıfırla (+0.3s)`).
pub(crate) fn format_sub_delay_inline_label(sub_delay: f64) -> String {
    if !sub_delay.is_finite() || sub_delay.abs() < 0.005 {
        "Sıfırla (0.0s)".to_string()
    } else if (sub_delay * 10.0).fract().abs() > 0.05 {
        format!("Sıfırla ({sub_delay:+.2}s)")
    } else {
        format!("Sıfırla ({sub_delay:+.1}s)")
    }
}

/// Resolves the concise active subtitle source badge label for Subtitle Studio headers.
pub(crate) fn active_subtitle_badge_label(app: &AetherApp) -> Option<String> {
    if let Some(lbl) = app
        .sub_active_source_label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(lbl.to_string());
    }
    if app.sub_translating {
        return Some(format!("AI Çeviri · {}", app.ai_active_engine_summary_tr()));
    }
    if let Some(idx) = app.sub_active_index {
        if let Some(cand) = app.sub_candidates.get(idx) {
            return Some(format!(
                "{} · {} ({}%)",
                cand.source,
                cand.lang_code.to_uppercase(),
                cand.match_score
            ));
        }
    }
    if let Some(sid) = app.mpv_state.active_sid {
        if let Some(tr) = app
            .mpv_state
            .tracks
            .iter()
            .find(|tr| tr.track_type == "sub" && tr.id == sid)
        {
            if !tr.external {
                if let Some(lang) = tr.lang.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    return Some(format!("Gömülü MKV ({})", lang.to_uppercase()));
                }
                if let Some(title) = tr.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    return Some(format!("Gömülü MKV · {title}"));
                }
                return Some(format!("Gömülü MKV (#{sid})"));
            }
            if let Some(title) = tr.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                return Some(title.to_string());
            }
        }
    }
    None
}

/// Formats a ranked stream into `(headline, speed_tag, tail_metadata)` for the
/// in-player `Kaynaklar` quick switcher drawer (zero Unicode emojis, zero duplicate seeders).
fn format_ranked_stream_row_parts(ranked: &RankedStream) -> (String, Option<String>, String) {
    let m = &ranked.meta;
    let mut headline_parts: Vec<String> = Vec::new();
    if m.resolution != Resolution::Unknown {
        headline_parts.push(m.resolution.label().to_string());
    }
    if m.is_dv {
        headline_parts.push("DV".to_string());
    }
    if m.is_hdr10_plus {
        headline_parts.push("HDR10+".to_string());
    } else if m.is_hdr && !m.is_dv {
        headline_parts.push("HDR".to_string());
    }
    if let Some(ref codec) = m.codec {
        let trimmed = codec.trim();
        if !trimmed.is_empty() {
            headline_parts.push(trimmed.to_string());
        }
    }
    if let Some(ref audio) = m.audio_label {
        let trimmed = audio.trim();
        if !trimmed.is_empty() {
            headline_parts.push(trimmed.to_string());
        }
    } else if m.is_atmos {
        headline_parts.push("Atmos".to_string());
    } else if m.is_truehd {
        headline_parts.push("TrueHD".to_string());
    } else if m.is_ddp {
        headline_parts.push("DD+".to_string());
    } else if m.is_surround {
        headline_parts.push("5.1".to_string());
    }
    let src_lbl = m.source.label();
    if !src_lbl.is_empty() && headline_parts.len() < 4 {
        headline_parts.push(src_lbl.to_string());
    }
    let headline = if headline_parts.is_empty() {
        let fallback = m.release_title.trim();
        if fallback.is_empty() {
            "Akış Kaynağı".to_string()
        } else {
            truncate_words(fallback, 44)
        }
    } else {
        headline_parts.join(" · ")
    };

    let speed_tag = m.speed_tag_tr();
    let mut meta_parts: Vec<String> = Vec::new();
    if speed_tag.is_none() {
        if m.is_cached {
            if let Some(ref prov) = m.debrid_provider {
                meta_parts.push(format!("{prov} Anında"));
            } else {
                meta_parts.push("Anında".to_string());
            }
        } else if let Some(seeders) = m.seeders {
            meta_parts.push(format!("{seeders} seed"));
        }
    }
    if let Some(ref sz) = m.size_label {
        let trimmed = sz.trim();
        if !trimmed.is_empty() {
            meta_parts.push(trimmed.to_string());
        }
    }
    if m.has_tr {
        meta_parts.push("TR".to_string());
    } else if m.is_multi && !m.is_foreign_primary {
        meta_parts.push("Multi".to_string());
    }
    let addon = m.addon_name.trim();
    if !addon.is_empty() {
        meta_parts.push(addon.to_string());
    }
    let tail_meta = if meta_parts.is_empty() && speed_tag.is_none() {
        truncate_words(&m.release_title, 54)
    } else {
        meta_parts.join(" · ")
    };

    (headline, speed_tag, tail_meta)
}

/// Formats a ranked stream into a crisp 2-line `(headline, metadata)` tuple for the
/// in-player `Kaynaklar` quick switcher drawer (zero Unicode emojis).
#[cfg_attr(not(test), allow(dead_code))]
fn format_ranked_stream_row(ranked: &RankedStream) -> (String, String) {
    let (headline, speed_tag, tail_meta) = format_ranked_stream_row_parts(ranked);
    let subtitle = match (speed_tag, tail_meta.is_empty()) {
        (Some(st), true) => st,
        (Some(st), false) => format!("{st} · {tail_meta}"),
        (None, _) => tail_meta,
    };
    (headline, subtitle)
}

// ============================================================================
// MAIN FULL-WINDOW CINEMA PLAYER STAGE (`Route::Player`)
// ============================================================================

/// Returns `(effective_time_pos, effective_duration)` for the cinema seekbar & Skip Intro.
/// In `--demo-player*` modes where `lavfi:testsrc2` reports a short demuxer buffer (`< 30s`),
/// projects a realistic live-advancing timeline (`00:14:22+` / `02:46:14`).
pub fn effective_cinema_timeline(app: &AetherApp) -> (f64, f64) {
    let mpv = &app.mpv_state;
    if app.demo_player_mode.is_some() && mpv.duration < 30.0 {
        let total = 9974.0_f64;
        let pos = (862.0 + mpv.time_pos.max(0.0)).min(total);
        (pos, total)
    } else {
        (mpv.time_pos.max(0.0), mpv.duration.max(0.0))
    }
}

/// Renders the Full-Window Cinema Player inside the single `AetherPlayer GPUI` window:
/// full-bleed video stage, feathered multi-stop cinema edge scrims, borderless floating
/// controls, Apple TV+ x uosc expanding scrub timeline, unified layered `Ayarlar` popover,
/// zero-nested-box frosted glass drawers (`Altyazı Stüdyosu`, `Bölümler`, `Kaynaklar`,
/// `Klavye Kısayolları`, `X-Ray`), Skip Intro, Up-Next, and OSD feedback.
pub fn render_cinema_player(
    app: &AetherApp,
    t: &ThemeTokens,
    window: &Window,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let mpv = &app.mpv_state;
    let is_gpu_direct = app.is_gpu_direct_surface();
    let has_video = app.has_active_player_video();
    let stage_bg = if is_gpu_direct {
        rgba(0x00000000)
    } else {
        rgb(0x000000).into()
    };
    let hud_visible = app.is_hud_effectively_visible();
    let is_fullscreen = window.is_fullscreen();
    let object_fit = match app.video_zoom_mode {
        VideoZoomMode::Fit | VideoZoomMode::Aspect16_9 | VideoZoomMode::Aspect4_3 => {
            ObjectFit::Contain
        }
        VideoZoomMode::Fill | VideoZoomMode::Ultrawide21_9 => ObjectFit::Cover,
    };

    let any_popover_open = app.any_player_popover_open();
    let settings_open =
        app.player_settings_open || app.shader_popover_open || app.audio_popover_open;
    if !settings_open || app.player_settings_page != PlayerSettingsPage::Root {
        set_sleep_timer_subpage_open(false);
    }
    if !app.pip_mode {
        reset_pip_pointer_state();
    }

    let (effective_time_pos, effective_duration) = effective_cinema_timeline(app);
    let pip_mode = app.pip_mode;
    let drop_accent = t.accent;

    // Next episode check using Wave 2 `is_in_up_next_window` (end credits or final 20s; suppressed on EndOfEpisode sleep timer)
    let up_next_info = if !pip_mode
        && !any_popover_open
        && !app.player_recovery_open
        && app.is_in_up_next_window(effective_time_pos, effective_duration)
    {
        app.now_playing_meta.as_ref().and_then(|meta| {
            let cur_ep = app.now_playing_episode.as_ref()?;
            let next_ep = meta.next_episode(cur_ep.season, cur_ep.episode)?;
            let remaining = (effective_duration - effective_time_pos).max(0.0);
            Some((next_ep.clone(), remaining))
        })
    } else {
        None
    };

    // Netflix Post-Play Movie Recommendations check (end credits, final 25s, or EOF for movies)
    let movie_post_play_candidates = if !pip_mode
        && !any_popover_open
        && !app.player_recovery_open
        && !app.movie_post_play_dismissed
        && up_next_info.is_none()
        && app.is_in_movie_post_play_window(effective_time_pos, effective_duration)
    {
        app.movie_post_play_candidates()
    } else {
        Vec::new()
    };
    let show_movie_post_play = !movie_post_play_candidates.is_empty();

    // Suppress Skip Intro / Credits pill whenever the series Up-Next or Movie Post-Play card is visible
    let active_skip = if !pip_mode
        && !app.playing_trailer
        && app.config.skip_intro_enabled
        && !any_popover_open
        && !app.player_recovery_open
        && up_next_info.is_none()
        && !show_movie_post_play
    {
        active_skip_segment(&app.skip_segments, effective_time_pos).cloned()
    } else {
        None
    };

    // Final-15s non-intrusive Sleep Timer pill
    let sleep_final_secs = if !pip_mode && !any_popover_open && !app.player_recovery_open {
        app.sleep_timer_remaining_secs().filter(|&s| s <= 15)
    } else {
        None
    };

    let show_ai_hud_pill =
        !pip_mode && app.sub_translating && !app.sub_studio_open && !app.player_recovery_open;
    let sleep_pill_extra_offset = if show_movie_post_play {
        236.0_f32
    } else if up_next_info.is_some() {
        178.0_f32
    } else if active_skip.is_some() {
        48.0_f32
    } else {
        0.0_f32
    };
    let ai_hud_extra_offset = if sleep_final_secs.is_some() {
        sleep_pill_extra_offset + 48.0
    } else if show_movie_post_play {
        236.0
    } else if up_next_info.is_some() {
        178.0
    } else if active_skip.is_some() {
        48.0
    } else {
        0.0
    };

    // Layer 2a: Play-blocking auto-bootstrap card (takes priority over Connecting Strip & Rebuffer Pill).
    let bootstrap_overlay = resolve_player_bootstrap_overlay(
        &app.bootstrap_state,
        pip_mode,
        mpv.first_frame_ready,
        app.player_recovery_open,
        app.pending_playback_after_bootstrap.is_some(),
    );

    // State A: Calm Floating Connecting Strip — strictly hidden on `first_frame_ready`,
    // `player_recovery_open`, or active play-blocking auto-bootstrap card.
    let show_connecting_strip = should_show_connecting_strip(
        pip_mode,
        mpv.first_frame_ready,
        app.player_recovery_open,
        app.player_shortcuts_open,
        mpv.error.is_some(),
        bootstrap_overlay.is_some(),
    );

    // Quiet mid-playback rebuffer capsule (only after first frame is already rendering).
    let show_rebuffer_pill = !pip_mode
        && mpv.first_frame_ready
        && mpv.buffering
        && !app.player_recovery_open
        && !app.player_shortcuts_open
        && bootstrap_overlay.is_none();

    let backdrop_url = app
        .now_playing_meta
        .as_ref()
        .and_then(|m| m.background.clone().or_else(|| metahub_background_url(&m.id)));

    div()
        .id("cinema-player-stage")
        .group("pip-stage")
        .relative()
        .size_full()
        .bg(stage_bg)
        .overflow_hidden()
        .drag_over::<ExternalPaths>(move |style, _, _, _| {
            style.border_2().border_color(drop_accent)
        })
        .on_drop::<ExternalPaths>(cx.listener(|this, paths: &ExternalPaths, _, cx| {
            cx.stop_propagation();
            this.handle_external_paths_drop(paths.paths(), cx);
        }))
        .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _window, cx| {
            if this.pip_mode {
                if ev.dragging() {
                    let mut st = PIP_POINTER_STATE.with(|c| c.get());
                    if let Some((x0, y0)) = st.down_pos {
                        if !st.dragged {
                            let dx = ev.position.x.as_f32() - x0;
                            let dy = ev.position.y.as_f32() - y0;
                            if dx * dx + dy * dy > 25.0 {
                                st.dragged = true;
                                st.down_pos = None;
                                PIP_POINTER_STATE.with(|c| c.set(st));
                                this.start_pip_window_drag();
                            }
                        }
                    }
                }
                return;
            }
            this.on_player_mouse_move(ev, cx);
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, ev: &MouseUpEvent, _window, cx| {
                if this.pip_mode {
                    let mut st = PIP_POINTER_STATE.with(|c| c.get());
                    if st.down_pos.is_some() && !st.dragged {
                        st.down_pos = None;
                        st.first_click_toggled_pause = true;
                        PIP_POINTER_STATE.with(|c| c.set(st));
                        this.mpv_toggle_pause(cx);
                    } else {
                        st.down_pos = None;
                        st.dragged = false;
                        PIP_POINTER_STATE.with(|c| c.set(st));
                    }
                    return;
                }
                this.on_player_mouse_up(ev, cx);
            }),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|this, ev: &MouseUpEvent, _window, cx| {
                if this.pip_mode {
                    let mut st = PIP_POINTER_STATE.with(|c| c.get());
                    st.down_pos = None;
                    st.dragged = false;
                    PIP_POINTER_STATE.with(|c| c.set(st));
                    return;
                }
                this.on_player_mouse_up(ev, cx);
            }),
        )
        // Layer 0: Direct GPU D3D11 stage (or SW BGRA frame fallback)
        .child(
            div()
                .id("cinema-video-canvas")
                .absolute()
                .inset_0()
                .bg(stage_bg)
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                        if this.pip_mode {
                            if ev.click_count >= 2 {
                                let st = PIP_POINTER_STATE.with(|c| c.get());
                                reset_pip_pointer_state();
                                if st.first_click_toggled_pause {
                                    this.mpv_toggle_pause(cx);
                                }
                                this.toggle_pip_mode(window, cx);
                            } else {
                                PIP_POINTER_STATE.with(|c| {
                                    c.set(PipPointerState {
                                        down_pos: Some((
                                            ev.position.x.as_f32(),
                                            ev.position.y.as_f32(),
                                        )),
                                        dragged: false,
                                        first_click_toggled_pause: false,
                                    });
                                });
                            }
                            return;
                        }
                        this.on_video_canvas_mouse_down(ev, window, cx);
                    }),
                )
                .on_scroll(cx.listener(|this, ev: &ScrollEvent, _window, cx| {
                    if this.pip_mode || !this.any_player_popover_open() {
                        let dy = ev.delta.pixel_delta(px(44.0)).y.as_f32();
                        if dy.is_finite() && dy.abs() >= 0.01 {
                            this.adjust_volume_by_wheel(dy, cx);
                            cx.stop_propagation();
                        }
                    }
                }))
                .map(|el| {
                    if is_gpu_direct {
                        if !has_video {
                            if let Some(ref url) = backdrop_url {
                                return el
                                    .child(
                                        img(url.clone())
                                            .size_full()
                                            .object_fit(ObjectFit::Cover)
                                            .opacity(0.28),
                                    )
                                    .child(
                                        div().absolute().inset_0().bg(linear_gradient(
                                            180.0,
                                            linear_color_stop(rgba(0x00000099), 0.0),
                                            linear_color_stop(rgba(0x000000e6), 1.0),
                                        )),
                                    );
                            }
                        }
                        el
                    } else if let Some(ref frame) = app.active_video_frame {
                        el.child(img(frame.image.clone()).size_full().object_fit(object_fit))
                    } else if let Some(ref url) = backdrop_url {
                        el.child(
                            img(url.clone())
                                .size_full()
                                .object_fit(ObjectFit::Cover)
                                .opacity(0.28),
                        )
                        .child(
                            div().absolute().inset_0().bg(linear_gradient(
                                180.0,
                                linear_color_stop(rgba(0x00000099), 0.0),
                                linear_color_stop(rgba(0x000000e6), 1.0),
                            )),
                        )
                    } else {
                        el
                    }
                }),
        )
        // Dedicated True Picture-in-Picture (Mini Oynatıcı) Hover-Only HUD
        .when(pip_mode, |el| el.child(render_pip_overlay(app, t, cx)))
        // Layer 1: Feathered Multi-Stop Top Scrim + Minimal Editorial Top Bar
        .when(!pip_mode && hud_visible, |el| {
            el.child(render_top_scrim(app, t, cx))
        })
        // Layer 2a: In-Player Auto-Bootstrap Progress Card OR State A Connecting Strip OR quiet mid-playback rebuffer pill
        .when_some(bootstrap_overlay, |el, state| {
            el.child(render_bootstrap_progress_card(state, t, cx))
        })
        .when(show_connecting_strip, |el| {
            el.child(render_connecting_strip(
                app,
                hud_visible,
                any_popover_open,
                t,
                cx,
            ))
        })
        .when(show_rebuffer_pill, |el| {
            el.child(render_rebuffer_pill(app, hud_visible, t, cx))
        })
        // Layer 2b: Floating Top-Center Hold-for-2x Speed Pill (does NOT wake full HUD!)
        .when(!pip_mode && app.hold_speed_active, |el| {
            el.child(render_hold_speed_pill(hud_visible, t))
        })
        // Layer 2c: Floating Top-Center OSD Capsule (hidden while Hold-for-2x pill is active)
        .when_some(
            app.player_osd
                .as_ref()
                .filter(|_| !pip_mode && !app.player_recovery_open && !app.hold_speed_active),
            |el, msg| el.child(render_osd_capsule(msg, t)),
        )
        // Layer 2d: Standalone Non-Blocking Ctrl+Shift+I Live Telemetry HUD (stays open during playback!)
        .when(!pip_mode && app.telemetry_hud_open && !app.player_recovery_open, |el| {
            el.child(render_telemetry_hud_overlay(app, hud_visible, t, cx))
        })
        // Layer 3a: Prime Video X-Ray Overlay (Left frosted glass panel)
        .when(!pip_mode && app.xray_open, |el| {
            el.child(render_xray_overlay(app, t, cx))
        })
        // Layer 3b: Unified Apple x Vidstack Layered Settings Popover (Speed / Audio / Shader / Display / Sleep Timer)
        .when(!pip_mode && settings_open, |el| {
            el.child(render_settings_popover(app, t, cx))
        })
        // Layer 3c: In-Player Episodes Drawer (key E)
        .when(!pip_mode && app.player_episodes_open, |el| {
            el.child(render_episodes_popover(app, t, cx))
        })
        // Layer 3d: In-Player Quick Source Switcher Drawer (key Q)
        .when(!pip_mode && app.player_sources_open, |el| {
            el.child(render_sources_popover(app, t, cx))
        })
        // Layer 3e: 3-Tab Subtitle Studio Drawer (key S)
        .when(!pip_mode && app.sub_studio_open, |el| {
            el.child(render_subtitle_popover(app, t, cx))
        })
        // Layer 3f: Skip Intro Pill (suppressed whenever Up-Next or Movie Post-Play card is visible)
        .when_some(active_skip, |el, seg| {
            el.child(render_skip_intro_pill(&seg, hud_visible, t, cx))
        })
        // Layer 3g: Netflix x Apple TV+ Up-Next Episode Card
        .when_some(up_next_info, |el, (next_ep, remaining)| {
            el.child(render_up_next_card(
                app,
                &next_ep,
                remaining,
                hud_visible,
                t,
                cx,
            ))
        })
        // Layer 3g1: Netflix Post-Play Movie Recommendations Card
        .when(show_movie_post_play, |el| {
            el.child(render_movie_post_play_card(
                app,
                &movie_post_play_candidates,
                hud_visible,
                t,
                cx,
            ))
        })
        // Layer 3g2: Non-intrusive bottom-right final-15s Sleep Timer pill
        .when_some(sleep_final_secs, |el, rem_secs| {
            el.child(render_sleep_timer_pill(
                rem_secs,
                hud_visible,
                sleep_pill_extra_offset,
                t,
                cx,
            ))
        })
        // Layer 3h: Compact Floating AI Translation HUD Progress Pill
        .when(show_ai_hud_pill, |el| {
            el.child(render_ai_progress_hud_pill(
                app,
                hud_visible,
                ai_hud_extra_offset,
                t,
                cx,
            ))
        })
        // Layer 3i: Flat Frosted Keyboard Shortcuts Overlay (key ?)
        .when(!pip_mode && app.player_shortcuts_open, |el| {
            el.child(render_shortcuts_overlay(t, cx))
        })
        // Layer 4: Feathered Multi-Stop Bottom Scrim + Borderless Floating Transport Bar
        .when(!pip_mode && hud_visible, |el| {
            el.child(render_bottom_cinema_bar(app, t, is_fullscreen, cx))
        })
        // Layer 5: State B — Interactive Source & Episode Recovery Overlay
        .when(!pip_mode && app.player_recovery_open, |el| {
            el.child(render_recovery_overlay(app, t, cx))
        })
        .into_any_element()
}

/// Dedicated ultra-clean hover-only Picture-in-Picture (Mini Oynatıcı) HUD:
/// hover-revealed frosted floating bottom control cluster + crisp 3px bottom progress hairline.
fn render_pip_overlay(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let mpv = &app.mpv_state;
    let (effective_pos, duration) = effective_cinema_timeline(app);
    let progress = if duration > 0.0 {
        (effective_pos / duration).clamp(0.0, 1.0) as f32
    } else {
        mpv.progress_ratio().clamp(0.0, 1.0) as f32
    };
    let is_paused_or_stopped = mpv.paused || (!mpv.playing && !app.has_active_player_video());
    let effective_vol = if mpv.muted {
        0.0
    } else {
        mpv.volume.clamp(0.0, 200.0)
    };

    div()
        .id("cinema-pip-overlay")
        .absolute()
        .inset_0()
        .flex()
        .flex_col()
        .justify_end()
        // Subtle hover-only bottom vignette for control legibility
        .child(
            div()
                .absolute()
                .bottom_0()
                .left_0()
                .right_0()
                .h(t.s(76.0))
                .opacity(0.0)
                .group_hover("pip-stage", |s| s.opacity(1.0))
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(rgba(0x00000000), 0.0),
                    linear_color_stop(rgba(0x000000b8), 1.0),
                )),
        )
        // Hover-revealed frosted floating bottom control cluster
        .child(
            div()
                .relative()
                .w_full()
                .px(t.s(10.0))
                .pb(t.s(12.0))
                .flex()
                .items_center()
                .justify_center()
                .opacity(0.0)
                .group_hover("pip-stage", |s| s.opacity(1.0))
                .child(
                    div()
                        .id("cinema-pip-controls")
                        .px(t.s(7.0))
                        .py(t.s(4.5))
                        .rounded_full()
                        .bg(rgba(0x111319e8))
                        .border_1()
                        .border_color(rgba(0xffffff1f))
                        .shadow(t.modal_shadow())
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(2.0))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| {
                                reset_pip_pointer_state();
                                cx.stop_propagation();
                            }),
                        )
                        .child(
                            cinema_icon_btn(
                                "pip-play-pause-btn",
                                t.s(30.0),
                                false,
                                if is_paused_or_stopped {
                                    icon_play(t.s(14.0), rgb(0xffffff))
                                } else {
                                    icon_pause(t.s(14.0), rgb(0xffffff))
                                },
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.mpv_toggle_pause(cx);
                            })),
                        )
                        .child(
                            cinema_icon_btn(
                                "pip-seek-back-10",
                                t.s(28.0),
                                false,
                                icon_skip_back_10(t.s(15.0), rgba(0xf5f5f7eb)),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.mpv_seek_rel(-10.0, cx);
                            })),
                        )
                        .child(
                            cinema_icon_btn(
                                "pip-seek-fwd-10",
                                t.s(28.0),
                                false,
                                icon_skip_fwd_10(t.s(15.0), rgba(0xf5f5f7eb)),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.mpv_seek_rel(10.0, cx);
                            })),
                        )
                        .child(
                            cinema_icon_btn(
                                "pip-mute-btn",
                                t.s(28.0),
                                false,
                                icon_speaker(
                                    t.s(14.5),
                                    if mpv.muted {
                                        t.status_err
                                    } else {
                                        rgba(0xf5f5f7eb)
                                    },
                                    mpv.muted,
                                    effective_vol,
                                ),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.mpv_toggle_mute(cx);
                            })),
                        )
                        .child(div().mx(t.s(3.0)).w(px(1.0)).h(t.s(16.0)).bg(rgba(0xffffff21)))
                        .child(
                            div()
                                .id("pip-return-cinema-btn")
                                .h(t.s(28.0))
                                .px(t.s(9.5))
                                .rounded_full()
                                .bg(rgba(0xffffff14))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(5.0))
                                .text_size(t.s(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(0xf5f5f7))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(0xf5f5f7)).text_color(rgb(0x09090c)))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_pip_mode(window, cx);
                                }))
                                .child("Sinema Moduna Dön"),
                        )
                        .child(
                            cinema_icon_btn(
                                "pip-close-btn",
                                t.s(28.0),
                                false,
                                icon_close(t.s(12.5), rgba(0xf5f5f7d9)),
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.exit_player_to_previous(Some(window), true, cx);
                            })),
                        ),
                ),
        )
        // Crisp 3px progress hairline pinned to the very bottom edge
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(3.0))
                .bg(rgba(0xffffff2e))
                .child(div().h_full().w(gpui::relative(progress)).bg(rgb(0xffffff))),
        )
        .into_any_element()
}

// ============================================================================
// LAYER 1: FEATHERED MULTI-STOP TOP SCRIM & MINIMAL EDITORIAL TOP BAR
// ============================================================================

fn render_top_scrim(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let mpv = &app.mpv_state;

    // Editorial headline: clean title only (episode & specs sit on the muted subline)
    let headline = if let Some(ref meta) = app.now_playing_meta {
        decode_html_entities(&meta.name)
    } else {
        mpv.media_title
            .as_deref()
            .map(decode_html_entities)
            .unwrap_or_else(|| "AetherPlayer Cinema".to_string())
    };

    // Single muted plain-text metadata subline: "Çevrimdışı · S1 E1 · The End · 1080p · DV · HEVC · EAC3"
    let mut subline_parts: Vec<String> = Vec::new();
    if app.now_playing_offline_id.is_some() {
        subline_parts.push("Çevrimdışı".to_string());
    }
    if let Some(ref ep) = app.now_playing_episode {
        subline_parts.push(format!("S{} E{}", ep.season, ep.episode));
        let ep_title = decode_html_entities(ep.title.trim());
        if !ep_title.is_empty() {
            subline_parts.push(ep_title);
        }
    }
    if app.playing_trailer {
        if let Some(ref src) = app.trailer_source_label {
            let trimmed = src.trim();
            if !trimmed.is_empty() {
                subline_parts.push(trimmed.to_string());
            }
        }
    }

    let mut specs: Vec<String> = Vec::new();
    if let Some(res_tag) = resolution_tag(mpv.width, mpv.height) {
        if !subline_parts.iter().any(|s| s.contains(&res_tag)) {
            specs.push(res_tag);
        }
    } else if let Some(ref st) = app.now_playing_stream {
        let r = st.meta.resolution.label();
        if !r.is_empty() {
            specs.push(r.to_string());
        }
    }
    if let Some(ref st) = app.now_playing_stream {
        if st.meta.is_dv {
            specs.push("DV".to_string());
        } else if st.meta.is_hdr10_plus {
            specs.push("HDR10+".to_string());
        } else if st.meta.is_hdr {
            specs.push("HDR".to_string());
        }
    }
    if let Some(vc) = friendly_video_codec(mpv.video_codec.as_deref()) {
        if vc != "LIBMPV" {
            specs.push(vc);
        } else if app.demo_player_mode.is_some() {
            specs.push("HEVC".to_string());
        }
    }
    if let Some(ac) = friendly_audio_codec(mpv.audio_codec.as_deref()) {
        specs.push(ac);
    } else if app.demo_player_mode.is_some() {
        specs.push("EAC3".to_string());
    }
    if specs.is_empty() && app.demo_player_mode.is_some() {
        specs = vec!["4K".to_string(), "HEVC".to_string(), "EAC3".to_string()];
    }
    subline_parts.extend(specs.into_iter().take(4));
    let subline_text = subline_parts.join(" · ");

    let is_trailer = app.playing_trailer;
    let feature_cta_label = match app.now_playing_meta.as_ref().map(|m| m.media_type.as_str()) {
        Some("series") => "Diziyi İzle",
        _ => "Filmi İzle",
    };
    let shortcuts_open = app.player_shortcuts_open;
    let always_on_top = app.always_on_top;

    div()
        .id("cinema-top-scrim")
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(t.s(112.0))
        // Stacked 2-layer non-interactive feathered exponential edge scrim
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(t.s(112.0))
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(rgba(0x00000080), 0.0),
                    linear_color_stop(rgba(0x00000000), 1.0),
                )),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(t.s(54.0))
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(rgba(0x0000007a), 0.0),
                    linear_color_stop(rgba(0x00000000), 1.0),
                )),
        )
        // Minimal Editorial Top Bar
        .child(
            div()
                .relative()
                .w_full()
                .px(t.s(24.0))
                .pt(t.s(18.0))
                .flex()
                .flex_row()
                .items_start()
                .justify_between()
                .gap(t.s(16.0))
                // Left: Single borderless 36x36 Back chevron + 2-line editorial title
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(12.0))
                        .flex_1()
                        .min_w_0()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| {
                                cx.stop_propagation();
                            }),
                        )
                        .child(
                            cinema_icon_btn(
                                "cinema-back-btn",
                                t.s(36.0),
                                false,
                                icon_back_chevron(t.s(18.0), rgb(0xf5f5f7)),
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.exit_player_to_previous(Some(window), true, cx);
                            })),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(t.s(8.0))
                                        .min_w_0()
                                        .when(is_trailer, |el| {
                                            el.child(
                                                div()
                                                    .flex_shrink_0()
                                                    .px(t.s(7.0))
                                                    .py(px(2.0))
                                                    .rounded(px(4.0))
                                                    .bg(rgb(0xf5f5f7))
                                                    .text_color(rgb(0x09090c))
                                                    .text_size(t.s(9.5))
                                                    .font_weight(FontWeight::BOLD)
                                                    .child("FRAGMAN"),
                                            )
                                        })
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_size(t.s(17.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(0xf5f5f7))
                                                .truncate()
                                                .child(headline),
                                        ),
                                )
                                .when(!subline_text.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .text_size(t.s(12.5))
                                            .font_weight(FontWeight::NORMAL)
                                            .text_color(rgba(0xf5f5f7a6))
                                            .truncate()
                                            .child(subline_text),
                                    )
                                }),
                        ),
                )
                // Right: Trailer CTA OR only 2 quiet borderless 36x36 icons (Pin + Shortcuts ?)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(4.0))
                        .flex_shrink_0()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| {
                                cx.stop_propagation();
                            }),
                        )
                        .when(is_trailer, |el| {
                            el.child(
                                div()
                                    .id("cinema-trailer-watch-feature-btn")
                                    .h(t.s(36.0))
                                    .px(t.s(16.0))
                                    .rounded_full()
                                    .bg(rgb(0xf5f5f7))
                                    .text_color(rgb(0x09090c))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_center()
                                    .gap(t.s(7.0))
                                    .text_size(t.s(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgb(0xffffff)))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.watch_feature_from_trailer(Some(window), cx);
                                    }))
                                    .child(icon_play(t.s(12.0), rgb(0x09090c)))
                                    .child(feature_cta_label),
                            )
                        })
                        .when(!is_trailer, |el| {
                            el.child(
                                div()
                                    .id("pip-toggle-btn")
                                    .w(t.s(36.0))
                                    .h(t.s(36.0))
                                    .rounded_full()
                                    .bg(rgba(0x00000000))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgba(0xffffff1f)))
                                    .tooltip(|_window, cx| {
                                        cx.new(|_| CinemaTooltipView("Mini Oynatıcı (P)".into()))
                                            .into()
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_pip_mode(window, cx);
                                    }))
                                    .child(icon_pip(t.s(15.5), rgba(0xf5f5f7de))),
                            )
                            .child(
                                div()
                                    .id("cinema-top-pin-btn")
                                    .relative()
                                    .w(t.s(36.0))
                                    .h(t.s(36.0))
                                    .rounded_full()
                                    .bg(if always_on_top {
                                        rgba(0xffffff1c)
                                    } else {
                                        rgba(0x00000000)
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.bg(if always_on_top {
                                            rgba(0xffffff28)
                                        } else {
                                            rgba(0xffffff1f)
                                        })
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_always_on_top(cx);
                                    }))
                                    .child(icon_pin(
                                        t.s(15.0),
                                        if always_on_top {
                                            rgb(0xf5f5f7)
                                        } else {
                                            rgba(0xf5f5f7de)
                                        },
                                    ))
                                    .when(always_on_top, |btn| {
                                        btn.child(
                                            div()
                                                .absolute()
                                                .bottom(px(3.5))
                                                .w(px(4.0))
                                                .h(px(4.0))
                                                .rounded_full()
                                                .bg(t.accent),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .id("cinema-top-shortcuts-btn")
                                    .w(t.s(36.0))
                                    .h(t.s(36.0))
                                    .rounded_full()
                                    .bg(if shortcuts_open {
                                        rgba(0xffffff24)
                                    } else {
                                        rgba(0x00000000)
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(t.s(15.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if shortcuts_open {
                                        rgb(0xf5f5f7)
                                    } else {
                                        rgba(0xf5f5f7de)
                                    })
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.bg(if shortcuts_open {
                                            rgba(0xffffff2e)
                                        } else {
                                            rgba(0xffffff1f)
                                        })
                                        .text_color(rgb(0xf5f5f7))
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_player_shortcuts_overlay(cx);
                                    }))
                                    .child("?"),
                            )
                        }),
                ),
        )
        .into_any_element()
}

// ============================================================================
// LAYER 2 & 5: AUTO-BOOTSTRAP CARD, STATE A CONNECTING STRIP, STATE B RECOVERY OVERLAY & OSD CAPSULE
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
enum PlayerBootstrapOverlayState {
    Running {
        active: RuntimeComponent,
        percent: u8,
        label: String,
    },
    Failed {
        component: RuntimeComponent,
        message: String,
    },
}

fn resolve_player_bootstrap_overlay(
    bootstrap_state: &FirstRunBootstrapState,
    pip_mode: bool,
    first_frame_ready: bool,
    player_recovery_open: bool,
    has_pending_playback: bool,
) -> Option<PlayerBootstrapOverlayState> {
    if pip_mode {
        return None;
    }
    match bootstrap_state {
        FirstRunBootstrapState::Running {
            active,
            percent,
            label,
            blocks_playback: true,
            ..
        } if !player_recovery_open => {
            let trimmed = label.trim();
            let status_label = if trimmed.is_empty() {
                format!("{} hazırlanıyor...", active.label_tr())
            } else {
                trimmed.to_string()
            };
            Some(PlayerBootstrapOverlayState::Running {
                active: *active,
                percent: (*percent).min(100),
                label: status_label,
            })
        }
        FirstRunBootstrapState::Failed { component, message }
            if !first_frame_ready && !player_recovery_open && has_pending_playback =>
        {
            let trimmed = message.trim();
            let clean_msg = if trimmed.is_empty() {
                "Bileşen otomatik olarak kurulamadı".to_string()
            } else {
                truncate_words(trimmed, 140)
            };
            Some(PlayerBootstrapOverlayState::Failed {
                component: *component,
                message: clean_msg,
            })
        }
        _ => None,
    }
}

fn should_show_connecting_strip(
    pip_mode: bool,
    first_frame_ready: bool,
    player_recovery_open: bool,
    player_shortcuts_open: bool,
    has_mpv_error: bool,
    bootstrap_overlay_active: bool,
) -> bool {
    !pip_mode
        && !first_frame_ready
        && !player_recovery_open
        && !bootstrap_overlay_active
        && !(player_shortcuts_open && !has_mpv_error)
}

fn bootstrap_progress_ratio(percent: u8) -> f32 {
    (percent.min(100) as f32 / 100.0).clamp(0.0, 1.0)
}

/// Centered frosted cinema card shown while AetherPlayer automatically provisions a
/// play-blocking runtime (`StreamingServer` or `Libmpv`) or offers one-click retry on failure.
/// Strictly hidden in PiP mode and suppresses the Connecting Strip while active.
fn render_bootstrap_progress_card(
    state: PlayerBootstrapOverlayState,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let card = div()
        .id("cinema-bootstrap-card")
        .w_full()
        .max_w(px(460.0))
        .rounded(px(18.0))
        .bg(rgba(0x111319f2))
        .border_1()
        .border_color(rgba(0xffffff1a))
        .shadow(t.modal_shadow())
        .overflow_hidden()
        .occlude()
        .px(t.s(22.0))
        .py(t.s(20.0))
        .flex()
        .flex_col()
        .gap(t.s(13.0))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
            }),
        )
        .on_scroll(cx.listener(|_, _, _, cx| {
            cx.stop_propagation();
        }));

    let content = match state {
        PlayerBootstrapOverlayState::Running {
            active,
            percent,
            label,
        } => {
            let ratio = bootstrap_progress_ratio(percent);
            card
                // Header: component title + %{percent} badge
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(t.s(12.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(9.0))
                                .child(
                                    div()
                                        .w(px(7.0))
                                        .h(px(7.0))
                                        .rounded_full()
                                        .bg(t.accent)
                                        .flex_shrink_0(),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(15.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(0xf5f5f7))
                                        .truncate()
                                        .child(active.label_tr()),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .px(t.s(9.0))
                                .py(px(3.0))
                                .rounded_full()
                                .bg(rgba(0xffffff14))
                                .text_size(t.s(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(0xf5f5f7))
                                .child(format!("%{percent}")),
                        ),
                )
                // Concise status line
                .child(
                    div()
                        .text_size(t.s(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgba(0xf5f5f7cc))
                        .child(label),
                )
                // Smooth 4px progress bar reflecting percent
                .child(
                    div()
                        .w_full()
                        .h(px(4.0))
                        .rounded_full()
                        .bg(rgba(0xffffff16))
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(ratio))
                                .rounded_full()
                                .bg(t.accent),
                        ),
                )
                // Reassuring subtext
                .child(
                    div()
                        .text_size(t.s(11.5))
                        .text_color(rgba(0xf5f5f78c))
                        .child(
                            "İlk seferlik otomatik kurulum — tamamlanınca oynatma kendiliğinden başlayacak",
                        ),
                )
                // Calm secondary pill: İptal
                .child(
                    div()
                        .pt(t.s(2.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_end()
                        .child(
                            div()
                                .id("cinema-bootstrap-cancel-btn")
                                .px(t.s(14.0))
                                .py(t.s(6.5))
                                .rounded_full()
                                .bg(rgba(0xffffff14))
                                .text_size(t.s(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(0xf5f5f7))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xffffff26)).text_color(rgb(0xffffff)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.cancel_runtime_bootstrap(cx);
                                }))
                                .child("İptal"),
                        ),
                )
        }
        PlayerBootstrapOverlayState::Failed { component, message } => card
            // Header: failed component title + subtle status pill
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(t.s(12.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(t.s(9.0))
                            .child(
                                div()
                                    .w(px(7.0))
                                    .h(px(7.0))
                                    .rounded_full()
                                    .bg(t.status_err)
                                    .flex_shrink_0(),
                            )
                            .child(
                                div()
                                    .text_size(t.s(15.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(0xf5f5f7))
                                    .truncate()
                                    .child(component.label_tr()),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(t.s(9.0))
                            .py(px(3.0))
                            .rounded_full()
                            .bg(t.status_err_bg)
                            .text_size(t.s(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.status_err)
                            .child("Kurulum başarısız"),
                    ),
            )
            // Concise failure message
            .child(
                div()
                    .text_size(t.s(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgba(0xf5f5f7cc))
                    .child(message),
            )
            // Calm recovery hint
            .child(
                div()
                    .text_size(t.s(11.5))
                    .text_color(rgba(0xf5f5f78c))
                    .child("Bağlantınızı kontrol edip kurulumu yeniden deneyebilirsiniz."),
            )
            // Clean actions: Kapat + Tekrar Dene
            .child(
                div()
                    .pt(t.s(2.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .gap(t.s(8.0))
                    .child(
                        div()
                            .id("cinema-bootstrap-dismiss-btn")
                            .px(t.s(14.0))
                            .py(t.s(6.5))
                            .rounded_full()
                            .bg(rgba(0xffffff14))
                            .text_size(t.s(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(0xf5f5f7))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgba(0xffffff26)).text_color(rgb(0xffffff)))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.cancel_runtime_bootstrap(cx);
                            }))
                            .child("Kapat"),
                    )
                    .child(
                        div()
                            .id("cinema-bootstrap-retry-btn")
                            .px(t.s(15.0))
                            .py(t.s(6.5))
                            .rounded_full()
                            .bg(t.cta_bg)
                            .text_size(t.s(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.cta_text)
                            .cursor_pointer()
                            .hover(|s| s.bg(t.cta_bg_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.bootstrap_single_runtime(component, true, cx);
                            }))
                            .child("Tekrar Dene"),
                    ),
            ),
    };

    div()
        .absolute()
        .inset_0()
        .px(t.s(24.0))
        .flex()
        .items_center()
        .justify_center()
        .child(content)
        .into_any_element()
}

/// State A — Calm Floating Connecting Strip.
/// Shown only while `!mpv.first_frame_ready && !app.player_recovery_open` and no play-blocking bootstrap card is active.
/// Displays 1-line live source telemetry, 2 immediate escape/control actions
/// (`Sonraki Kaynağı Dene`, `Kaynak / Bölüm Seç`), and a 2px hairline bottom progress bar.
fn render_connecting_strip(
    app: &AetherApp,
    hud_visible: bool,
    any_popover_open: bool,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let mpv = &app.mpv_state;
    let is_trailer = app.playing_trailer;
    let trailer_error = is_trailer && mpv.error.is_some();

    let (telemetry_line, progress_ratio) = if trailer_error {
        (
            mpv.error
                .as_deref()
                .map(|e| format!("Fragman başlatılamadı · {}", truncate_words(e, 56)))
                .unwrap_or_else(|| "Fragman başlatılamadı".to_string()),
            1.0_f32,
        )
    } else {
        format_connecting_telemetry_parts(
            app.now_playing_stream.as_ref(),
            mpv.failover.active,
            mpv.failover.switching,
            mpv.failover.current_index,
            mpv.failover.total_candidates,
            mpv.failover.current_label.as_deref(),
            mpv.buffering,
            mpv.cache_buffering_state,
            app.streams_loading,
            is_trailer,
            app.trailer_source_label.as_deref(),
        )
    };

    let dot_color = if trailer_error {
        t.status_err
    } else if let Some(ref st) = app.now_playing_stream {
        speed_tier_dot_color(st.meta.speed_tier, t).unwrap_or(t.accent)
    } else {
        t.accent
    };

    let feature_cta_label = match app.now_playing_meta.as_ref().map(|m| m.media_type.as_str()) {
        Some("series") => "Diziyi İzle",
        _ => "Filmi İzle",
    };

    // Anchor cleanly at lower-center above the transport bar, or shift to top-center if a bottom popover is open.
    let outer = if any_popover_open {
        let top_offset = if app.player_osd.is_some() {
            t.s(114.0)
        } else {
            t.s(78.0)
        };
        div()
            .absolute()
            .top(top_offset)
            .left_0()
            .right_0()
            .px(t.s(24.0))
            .flex()
            .justify_center()
    } else {
        let bottom_offset = if hud_visible { t.s(128.0) } else { t.s(44.0) };
        div()
            .absolute()
            .bottom(bottom_offset)
            .left_0()
            .right_0()
            .px(t.s(24.0))
            .flex()
            .justify_center()
    };

    outer
        .child(
            div()
                .id("cinema-connecting-strip")
                .relative()
                .max_w(t.s(760.0))
                .rounded(px(14.0))
                .bg(rgba(0x111319ee))
                .border_1()
                .border_color(rgba(0xffffff1a))
                .shadow(t.modal_shadow())
                .overflow_hidden()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }),
                )
                .on_scroll(cx.listener(|_, _, _, cx| {
                    cx.stop_propagation();
                }))
                .child(
                    div()
                        .px(t.s(16.0))
                        .py(t.s(11.0))
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(t.s(14.0))
                        // Left: 1-line calm source telemetry
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(9.0))
                                .min_w_0()
                                .child(
                                    div()
                                        .w(px(6.5))
                                        .h(px(6.5))
                                        .rounded_full()
                                        .bg(dot_color)
                                        .flex_shrink_0(),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(0xf5f5f7))
                                        .truncate()
                                        .child(telemetry_line),
                                ),
                        )
                        // Right: 2 immediate non-trapping action buttons
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(6.0))
                                .when(!is_trailer, |row| {
                                    row.child(
                                        div()
                                            .id("cinema-connecting-skip-btn")
                                            .px(t.s(12.0))
                                            .py(t.s(5.5))
                                            .rounded_full()
                                            .bg(rgba(0xffffff14))
                                            .text_size(t.s(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(0xf5f5f7))
                                            .cursor_pointer()
                                            .hover(|s| {
                                                s.bg(rgba(0xffffff26)).text_color(rgb(0xffffff))
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.skip_to_next_stream_candidate(cx);
                                            }))
                                            .child("Sonraki Kaynağı Dene"),
                                    )
                                    .child(
                                        div()
                                            .id("cinema-connecting-recovery-btn")
                                            .px(t.s(12.5))
                                            .py(t.s(5.5))
                                            .rounded_full()
                                            .bg(rgb(0xf5f5f7))
                                            .text_size(t.s(11.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(0x09090c))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(rgb(0xffffff)))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.open_player_recovery_overlay(cx);
                                            }))
                                            .child("Kaynak / Bölüm Seç"),
                                    )
                                })
                                .when(is_trailer, |row| {
                                    row.child(
                                        div()
                                            .id("cinema-connecting-watch-feature-btn")
                                            .px(t.s(12.5))
                                            .py(t.s(5.5))
                                            .rounded_full()
                                            .bg(rgb(0xf5f5f7))
                                            .text_size(t.s(11.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(0x09090c))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(rgb(0xffffff)))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.watch_feature_from_trailer(Some(window), cx);
                                            }))
                                            .child(feature_cta_label),
                                    )
                                    .child(
                                        div()
                                            .id("cinema-connecting-back-btn")
                                            .px(t.s(12.0))
                                            .py(t.s(5.5))
                                            .rounded_full()
                                            .bg(rgba(0xffffff14))
                                            .text_size(t.s(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(0xf5f5f7))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(rgba(0xffffff26)))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.exit_player_to_previous(
                                                    Some(window),
                                                    true,
                                                    cx,
                                                );
                                            }))
                                            .child("Detaya Dön"),
                                    )
                                }),
                        ),
                )
                // Subtle 2px hairline progress indicator along the bottom edge
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(2.0))
                        .bg(rgba(0xffffff14))
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(progress_ratio))
                                .bg(if trailer_error { t.status_err } else { t.accent }),
                        ),
                ),
        )
        .into_any_element()
}

/// Minimal non-intrusive rebuffer capsule shown only during mid-playback cache stalls
/// after `first_frame_ready` is already true.
fn render_rebuffer_pill(
    app: &AetherApp,
    hud_visible: bool,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let pct = app.mpv_state.cache_buffering_state.clamp(0, 100);
    let label = if pct > 0 {
        format!("Önbellek hazırlanıyor · %{pct}")
    } else {
        "Önbellek hazırlanıyor".to_string()
    };
    let bottom_offset = if hud_visible { t.s(128.0) } else { t.s(44.0) };

    div()
        .absolute()
        .bottom(bottom_offset)
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(
            div()
                .id("cinema-rebuffer-pill")
                .px(t.s(14.0))
                .py(t.s(7.5))
                .rounded_full()
                .bg(rgba(0x111319e6))
                .border_1()
                .border_color(rgba(0xffffff1a))
                .shadow(t.modal_shadow())
                .occlude()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(10.0))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }),
                )
                .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(t.status_warn))
                .child(
                    div()
                        .text_size(t.s(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(0xf5f5f7))
                        .child(label),
                )
                .when(!app.playing_trailer, |row| {
                    row.child(
                        div()
                            .id("cinema-rebuffer-open-recovery")
                            .px(t.s(9.5))
                            .py(px(3.0))
                            .rounded_full()
                            .bg(rgba(0xffffff16))
                            .text_size(t.s(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgba(0xf5f5f7e6))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgba(0xffffff28)).text_color(rgb(0xffffff)))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_player_recovery_overlay(cx);
                            }))
                            .child("Kaynak Değiştir"),
                    )
                }),
        )
        .into_any_element()
}

/// State B — Interactive Source & Episode Recovery Overlay (`560px–620px` frosted dark cinema card).
/// Auto-opened on failover exhaustion, pre-frame error, or 0 streams; also opened manually via
/// `"Kaynak / Bölüm Seç"` or bottom-bar `"Kaynaklar"`.
fn render_recovery_overlay(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let mpv = &app.mpv_state;
    let meta = app.now_playing_meta.as_ref().or(app.detail_meta.as_ref());
    let title = meta
        .map(|m| decode_html_entities(&m.name))
        .or_else(|| mpv.media_title.as_deref().map(decode_html_entities))
        .unwrap_or_else(|| "Oynatıcı".to_string());

    let is_series = meta
        .map(|m| m.media_type == "series" || !m.episodes.is_empty())
        .unwrap_or(false)
        || app.now_playing_episode.is_some();

    let ep_badge = app
        .now_playing_episode
        .as_ref()
        .map(|ep| format!("S{:02} E{:02}", ep.season, ep.episode));
    let ep_subtitle = app.now_playing_episode.as_ref().and_then(|ep| {
        let decoded = decode_html_entities(ep.title.trim());
        let cleaned = decoded.trim();
        (!cleaned.is_empty()).then(|| cleaned.to_string())
    });

    let total_sources = app.stream_rank.ranked.len();
    let status_line = if app.streams_loading {
        "Kaynaklar eklentilerden taranıyor...".to_string()
    } else if app.player_zero_streams || total_sources == 0 {
        if is_series {
            "Bu bölüm için oynatılabilir kaynak bulunamadı".to_string()
        } else {
            "Bu içerik için oynatılabilir kaynak bulunamadı".to_string()
        }
    } else if mpv.failover.exhausted || (!mpv.first_frame_ready && mpv.error.is_some()) {
        if is_series {
            "Otomatik kaynaklar bağlanamadı — başka bir kaynak veya bölüm seçin".to_string()
        } else {
            "Otomatik kaynaklar bağlanamadı — başka bir kaynak seçin veya yenileyin".to_string()
        }
    } else if is_series {
        "Kaynak ve Bölüm Seçici".to_string()
    } else {
        "Kaynak Seçici".to_string()
    };

    let active_idx = app.active_stream_ranked_index();
    let has_video = app.has_active_player_video();
    let shown_count = total_sources.min(20);

    // Inline season & episode switcher data (only for series with episode catalog)
    let mut seasons: Vec<u32> = if let Some(m) = meta {
        if !m.seasons.is_empty() {
            m.seasons.clone()
        } else {
            m.episodes.iter().map(|e| e.season).collect()
        }
    } else {
        Vec::new()
    };
    seasons.sort_by_key(|&s| if s == 0 { u32::MAX } else { s });
    seasons.dedup();

    let active_season = if seasons.contains(&app.player_episodes_season) {
        app.player_episodes_season
    } else {
        app.now_playing_episode
            .as_ref()
            .map(|ep| ep.season)
            .filter(|s| seasons.contains(s))
            .or_else(|| seasons.first().copied())
            .unwrap_or(1)
    };
    let season_episodes = meta
        .map(|m| m.episodes_for_season(active_season))
        .unwrap_or_default();
    let active_ep_pair = app
        .now_playing_episode
        .as_ref()
        .map(|ep| (ep.season, ep.episode));
    let show_episode_switcher = !seasons.is_empty() && !season_episodes.is_empty();

    div()
        .id("cinema-recovery-backdrop")
        .absolute()
        .inset_0()
        .bg(rgba(0x050608ad))
        .occlude()
        .px(t.s(20.0))
        .py(t.s(24.0))
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                if this.has_active_player_video() {
                    this.close_player_recovery_overlay(cx);
                }
            }),
        )
        .on_scroll(cx.listener(|_, _, _, cx| {
            cx.stop_propagation();
        }))
        .child(
            div()
                .id("cinema-recovery-card")
                .w(t.s(600.0))
                .max_w(gpui::relative(0.94))
                .max_h(gpui::relative(0.86))
                .rounded(px(18.0))
                .bg(rgba(0x111319f5))
                .border_1()
                .border_color(rgba(0xffffff1a))
                .shadow(t.modal_shadow())
                .overflow_hidden()
                .occlude()
                .flex()
                .flex_col()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }),
                )
                .on_scroll(cx.listener(|_, _, _, cx| {
                    cx.stop_propagation();
                }))
                // 1. Header: Title + S01 E02 badge + human status line + Close button
                .child(
                    div()
                        .px(t.s(20.0))
                        .pt(t.s(18.0))
                        .pb(t.s(14.0))
                        .border_b_1()
                        .border_color(rgba(0xffffff12))
                        .flex()
                        .flex_row()
                        .items_start()
                        .justify_between()
                        .gap(t.s(12.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(t.s(8.0))
                                        .min_w_0()
                                        .child(
                                            div()
                                                .text_size(t.s(16.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(0xf5f5f7))
                                                .truncate()
                                                .child(title),
                                        )
                                        .when_some(ep_badge, |row, badge| {
                                            row.child(
                                                div()
                                                    .flex_shrink_0()
                                                    .px(t.s(8.0))
                                                    .py(px(2.5))
                                                    .rounded(px(6.0))
                                                    .bg(rgba(0xffffff14))
                                                    .text_size(t.s(10.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(rgb(0xf5f5f7))
                                                    .child(badge),
                                            )
                                        }),
                                )
                                .when_some(ep_subtitle, |col, sub| {
                                    col.child(
                                        div()
                                            .text_size(t.s(11.5))
                                            .text_color(rgba(0xf5f5f78c))
                                            .truncate()
                                            .child(sub),
                                    )
                                })
                                .child(
                                    div()
                                        .text_size(t.s(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(
                                            if mpv.failover.exhausted
                                                || app.player_zero_streams
                                                || (!mpv.first_frame_ready && mpv.error.is_some())
                                            {
                                                rgba(0xf5f5f7d9)
                                            } else {
                                                rgba(0xf5f5f799)
                                            },
                                        )
                                        .child(status_line),
                                ),
                        )
                        .child(
                            cinema_icon_btn(
                                "cinema-recovery-close",
                                t.s(30.0),
                                false,
                                icon_close(t.s(13.5), rgba(0xf5f5f7bf)),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_player_recovery_overlay(cx);
                            })),
                        ),
                )
                // 2. Top Action Bar: Otomatik Tekrar Dene | Kaynakları Yenile | Detaya Dön
                .child(
                    div()
                        .px(t.s(20.0))
                        .py(t.s(12.0))
                        .border_b_1()
                        .border_color(rgba(0xffffff12))
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(t.s(8.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap(t.s(8.0))
                                .child(
                                    div()
                                        .id("cinema-recovery-retry-auto")
                                        .h(t.s(34.0))
                                        .px(t.s(15.0))
                                        .rounded_full()
                                        .bg(rgb(0xf5f5f7))
                                        .text_color(rgb(0x09090c))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(t.s(7.0))
                                        .text_size(t.s(12.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(rgb(0xffffff)))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.retry_auto_failover_from_recovery(cx);
                                        }))
                                        .child(icon_play(t.s(11.0), rgb(0x09090c)))
                                        .child("Otomatik Tekrar Dene"),
                                )
                                .child(
                                    div()
                                        .id("cinema-recovery-refresh")
                                        .h(t.s(34.0))
                                        .px(t.s(14.0))
                                        .rounded_full()
                                        .bg(rgba(0xffffff14))
                                        .text_color(rgb(0xf5f5f7))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(t.s(7.0))
                                        .text_size(t.s(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .cursor_pointer()
                                        .hover(|s| {
                                            s.bg(rgba(0xffffff24)).text_color(rgb(0xffffff))
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.refresh_streams_in_player(cx);
                                        }))
                                        .child(if app.streams_loading {
                                            div()
                                                .w(px(6.0))
                                                .h(px(6.0))
                                                .rounded_full()
                                                .bg(t.accent)
                                                .into_any_element()
                                        } else {
                                            icon_refresh(t.s(13.0), rgba(0xf5f5f7dc))
                                        })
                                        .child(if app.streams_loading {
                                            "Yenileniyor..."
                                        } else {
                                            "Kaynakları Yenile"
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .id("cinema-recovery-back-detail")
                                .h(t.s(34.0))
                                .px(t.s(12.0))
                                .rounded_full()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(5.0))
                                .text_size(t.s(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgba(0xf5f5f7a6))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xffffff12)).text_color(rgb(0xffffff)))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.exit_player_to_previous(Some(window), true, cx);
                                }))
                                .child(icon_chevron_left(t.s(13.0), rgba(0xf5f5f7a6)))
                                .child("Detaya Dön"),
                        ),
                )
                // 3. Interactive Source List (top ranked alternatives, scrollable)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .px(t.s(20.0))
                                .pt(t.s(10.0))
                                .pb(t.s(6.0))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(t.s(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgba(0xf5f5f770))
                                        .child(format!("SIRALANMIŞ KAYNAKLAR ({total_sources})")),
                                )
                                .when(total_sources > 8, |hdr| {
                                    hdr.child(
                                        div()
                                            .text_size(t.s(10.5))
                                            .text_color(rgba(0xf5f5f766))
                                            .child(format!("İlk {shown_count} kaynak")),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .id("cinema-recovery-sources-scroll")
                                .max_h(t.s(310.0))
                                .overflow_y_scroll()
                                .px(t.s(12.0))
                                .pb(t.s(10.0))
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .when(total_sources == 0, |el| {
                                    el.child(
                                        div()
                                            .px(t.s(10.0))
                                            .py(t.s(22.0))
                                            .text_size(t.s(12.0))
                                            .line_height(t.s(18.0))
                                            .text_color(rgba(0xf5f5f788))
                                            .child(if app.streams_loading {
                                                "Eklentilerden oynatılabilir kaynaklar alınıyor..."
                                            } else {
                                                "Listelenecek kaynak yok. 'Kaynakları Yenile' ile eklentileri tekrar sorgulayabilir veya başka bir bölüm seçebilirsiniz."
                                            }),
                                    )
                                })
                                .children(
                                    app.stream_rank
                                        .ranked
                                        .iter()
                                        .take(shown_count)
                                        .enumerate()
                                        .map(|(idx, ranked)| {
                                            let is_active = has_video && active_idx == Some(idx);
                                            let is_tried =
                                                app.is_stream_blacklisted(&ranked.stream);
                                            let (quality, speed_chip, summary) =
                                                format_recovery_stream_row_parts(ranked);
                                            let dot_color =
                                                speed_tier_dot_color(ranked.meta.speed_tier, t);
                                            let is_fast = matches!(
                                                ranked.meta.speed_tier,
                                                SpeedTier::InstantHttp | SpeedTier::Jet
                                            );

                                            div()
                                                .id(SharedString::from(format!(
                                                    "cinema-recovery-source-{idx}"
                                                )))
                                                .px(t.s(10.0))
                                                .py(t.s(8.5))
                                                .rounded(px(10.0))
                                                .bg(if is_active {
                                                    rgba(0xffffff12)
                                                } else {
                                                    rgba(0x00000000)
                                                })
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .justify_between()
                                                .gap(t.s(10.0))
                                                .cursor_pointer()
                                                .hover(move |s| {
                                                    s.bg(if is_active {
                                                        rgba(0xffffff1a)
                                                    } else {
                                                        rgba(0xffffff10)
                                                    })
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.player_recovery_open = false;
                                                    this.switch_player_stream_index(idx, cx);
                                                }))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .flex()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(t.s(8.0))
                                                        // Quality badge (4K / 1080p / 720p)
                                                        .child(
                                                            div()
                                                                .flex_shrink_0()
                                                                .min_w(t.s(46.0))
                                                                .px(t.s(7.0))
                                                                .py(px(3.0))
                                                                .rounded(px(6.0))
                                                                .bg(if is_tried {
                                                                    rgba(0xffffff0a)
                                                                } else {
                                                                    rgba(0xffffff16)
                                                                })
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .text_size(t.s(11.0))
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(if is_tried {
                                                                    rgba(0xf5f5f780)
                                                                } else {
                                                                    rgb(0xf5f5f7)
                                                                })
                                                                .child(quality),
                                                        )
                                                        // SpeedTier chip (Jet / Hızlı / Orta)
                                                        .when_some(speed_chip, |row, chip| {
                                                            row.child(
                                                                div()
                                                                    .flex_shrink_0()
                                                                    .px(t.s(7.5))
                                                                    .py(px(3.0))
                                                                    .rounded(px(6.0))
                                                                    .bg(rgba(0xffffff0d))
                                                                    .flex()
                                                                    .flex_row()
                                                                    .items_center()
                                                                    .gap(px(5.0))
                                                                    .when_some(
                                                                        dot_color,
                                                                        |c, dot| {
                                                                            c.child(
                                                                                div()
                                                                                    .w(px(5.5))
                                                                                    .h(px(5.5))
                                                                                    .rounded_full()
                                                                                    .bg(if is_tried {
                                                                                        dot.alpha(0.45)
                                                                                    } else {
                                                                                        dot
                                                                                    }),
                                                                            )
                                                                        },
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .text_size(t.s(10.5))
                                                                            .font_weight(
                                                                                if is_fast {
                                                                                    FontWeight::SEMIBOLD
                                                                                } else {
                                                                                    FontWeight::MEDIUM
                                                                                },
                                                                            )
                                                                            .text_color(if is_tried {
                                                                                rgba(0xf5f5f770)
                                                                            } else if is_fast {
                                                                                rgb(0xf5f5f7)
                                                                            } else {
                                                                                rgba(0xf5f5f7bf)
                                                                            })
                                                                            .child(chip),
                                                                    ),
                                                            )
                                                        })
                                                        // Seed / size / addon / audio summary
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .text_size(t.s(11.5))
                                                                .text_color(if is_tried {
                                                                    rgba(0xf5f5f76e)
                                                                } else {
                                                                    rgba(0xf5f5f7bf)
                                                                })
                                                                .truncate()
                                                                .child(summary),
                                                        )
                                                        // Subtle "Denendi" dim tag for session-failed streams
                                                        .when(is_tried, |row| {
                                                            row.child(
                                                                div()
                                                                    .flex_shrink_0()
                                                                    .px(t.s(6.5))
                                                                    .py(px(2.0))
                                                                    .rounded(px(5.0))
                                                                    .bg(rgba(0xffffff0a))
                                                                    .text_size(t.s(10.0))
                                                                    .font_weight(FontWeight::MEDIUM)
                                                                    .text_color(rgba(0xf5f5f76e))
                                                                    .child("Denendi"),
                                                            )
                                                        }),
                                                )
                                                // Right: 1-click Oynat button
                                                .child(
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "cinema-recovery-play-{idx}"
                                                        )))
                                                        .flex_shrink_0()
                                                        .px(t.s(11.5))
                                                        .py(t.s(5.0))
                                                        .rounded_full()
                                                        .bg(if is_active {
                                                            rgba(0xffffff22)
                                                        } else if is_tried {
                                                            rgba(0xffffff0e)
                                                        } else {
                                                            rgba(0xffffff18)
                                                        })
                                                        .text_size(t.s(11.0))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(if is_tried {
                                                            rgba(0xf5f5f7a6)
                                                        } else {
                                                            rgb(0xf5f5f7)
                                                        })
                                                        .cursor_pointer()
                                                        .hover(|s| {
                                                            s.bg(rgb(0xf5f5f7))
                                                                .text_color(rgb(0x09090c))
                                                        })
                                                        .on_mouse_down(
                                                            MouseButton::Left,
                                                            cx.listener(|_, _, _, cx| {
                                                                cx.stop_propagation();
                                                            }),
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                cx.stop_propagation();
                                                                this.player_recovery_open = false;
                                                                this.switch_player_stream_index(
                                                                    idx, cx,
                                                                );
                                                            },
                                                        ))
                                                        .child(if is_active {
                                                            "Aktif"
                                                        } else {
                                                            "Oynat"
                                                        }),
                                                )
                                        }),
                                ),
                        ),
                )
                // 4. Inline Season & Episode Switcher (series only)
                .when(show_episode_switcher, |card| {
                    card.child(
                        div()
                            .border_t_1()
                            .border_color(rgba(0xffffff12))
                            .px(t.s(20.0))
                            .py(t.s(13.0))
                            .bg(rgba(0xffffff05))
                            .flex()
                            .flex_col()
                            .gap(t.s(9.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(t.s(8.0))
                                    .child(
                                        div()
                                            .text_size(t.s(10.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgba(0xf5f5f770))
                                            .child("BÖLÜM DEĞİŞTİR"),
                                    )
                                    .child(
                                        div()
                                            .text_size(t.s(10.5))
                                            .text_color(rgba(0xf5f5f766))
                                            .child(format!("{} bölüm", season_episodes.len())),
                                    ),
                            )
                            // Horizontal Season Pills (wraps cleanly on multi-season shows)
                            .child(
                                div()
                                    .id("cinema-recovery-seasons-strip")
                                    .w_full()
                                    .max_h(t.s(64.0))
                                    .overflow_y_scroll()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .flex_wrap()
                                            .items_center()
                                            .gap(t.s(6.0))
                                            .children(seasons.into_iter().map(|s| {
                                                let selected = s == active_season;
                                                let label = if s == 0 {
                                                    "Özel".to_string()
                                                } else {
                                                    format!("Sezon {s}")
                                                };
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "cinema-recovery-season-{s}"
                                                    )))
                                                    .flex_shrink_0()
                                                    .px(t.s(10.5))
                                                    .py(t.s(4.5))
                                                    .rounded_full()
                                                    .bg(if selected {
                                                        rgb(0xf5f5f7).into()
                                                    } else {
                                                        rgba(0xffffff10)
                                                    })
                                                    .text_size(t.s(11.0))
                                                    .font_weight(if selected {
                                                        FontWeight::SEMIBOLD
                                                    } else {
                                                        FontWeight::MEDIUM
                                                    })
                                                    .text_color(if selected {
                                                        rgb(0x09090c)
                                                    } else {
                                                        rgba(0xf5f5f7bf)
                                                    })
                                                    .cursor_pointer()
                                                    .hover(move |st| {
                                                        if selected {
                                                            st.bg(rgb(0xffffff))
                                                        } else {
                                                            st.bg(rgba(0xffffff1e))
                                                                .text_color(rgb(0xffffff))
                                                        }
                                                    })
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.select_player_episodes_season(
                                                                s, cx,
                                                            );
                                                        },
                                                    ))
                                                    .child(label)
                                            })),
                                    ),
                            )
                            // Compact Scrollable Episode Strip (B1, B2, ... with title — mouse-wheel friendly wrap)
                            .child(
                                div()
                                    .id("cinema-recovery-episodes-strip")
                                    .w_full()
                                    .max_h(t.s(86.0))
                                    .overflow_y_scroll()
                                    .pb(px(2.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .flex_wrap()
                                            .items_center()
                                            .gap(t.s(6.0))
                                            .children(season_episodes.into_iter().map(|ep| {
                                                let ep_season = ep.season;
                                                let ep_num = ep.episode;
                                                let is_cur =
                                                    active_ep_pair == Some((ep_season, ep_num));
                                                let ep_title =
                                                    truncate_words(&decode_html_entities(&ep.title), 24);
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "cinema-recovery-ep-{ep_season}-{ep_num}"
                                                    )))
                                                    .flex_shrink_0()
                                                    .max_w(t.s(188.0))
                                                    .px(t.s(10.0))
                                                    .py(t.s(6.5))
                                                    .rounded(px(9.0))
                                                    .bg(if is_cur {
                                                        rgba(0xffffff1c)
                                                    } else {
                                                        rgba(0xffffff0b)
                                                    })
                                                    .border_1()
                                                    .border_color(if is_cur {
                                                        rgba(0xffffff38)
                                                    } else {
                                                        rgba(0xffffff10)
                                                    })
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(t.s(6.0))
                                                    .cursor_pointer()
                                                    .hover(move |st| {
                                                        st.bg(if is_cur {
                                                            rgba(0xffffff26)
                                                        } else {
                                                            rgba(0xffffff18)
                                                        })
                                                    })
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.switch_player_episode(
                                                                ep_season, ep_num, cx,
                                                            );
                                                        },
                                                    ))
                                                    .child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .text_size(t.s(11.0))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(if is_cur {
                                                                rgb(0xffffff)
                                                            } else {
                                                                rgba(0xf5f5f7e6)
                                                            })
                                                            .child(format!("B{ep_num}")),
                                                    )
                                                    .when(!ep_title.is_empty(), |chip| {
                                                        chip.child(
                                                            div()
                                                                .text_size(t.s(11.0))
                                                                .text_color(if is_cur {
                                                                    rgba(0xf5f5f7d9)
                                                                } else {
                                                                    rgba(0xf5f5f78c)
                                                                })
                                                                .truncate()
                                                                .child(ep_title),
                                                        )
                                                    })
                                            })),
                                    ),
                            ),
                    )
                }),
        )
        .into_any_element()
}

fn render_hold_speed_pill(hud_visible: bool, t: &ThemeTokens) -> AnyElement {
    let top_offset = if hud_visible { t.s(74.0) } else { t.s(26.0) };
    div()
        .id("cinema-hold-speed-pill")
        .absolute()
        .top(top_offset)
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(
            div()
                .px(t.s(15.0))
                .py(t.s(7.0))
                .rounded_full()
                .bg(rgba(0x111319eb))
                .border_1()
                .border_color(rgba(0xffffff21))
                .shadow(t.modal_shadow())
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(7.0))
                .child(icon_fast_forward(t.s(12.5), rgb(0xf5f5f7)))
                .child(
                    div()
                        .text_size(t.s(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(0xf5f5f7))
                        .child("2× Hızlı İleri"),
                ),
        )
        .into_any_element()
}

fn render_osd_capsule(message: &str, t: &ThemeTokens) -> AnyElement {
    div()
        .absolute()
        .top(t.s(72.0))
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(
            div()
                .px(t.s(15.0))
                .py(t.s(7.0))
                .rounded_full()
                .bg(rgba(0x111319eb))
                .border_1()
                .border_color(rgba(0xffffff1a))
                .shadow(t.modal_shadow())
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(8.0))
                .child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(rgb(0xf5f5f7)))
                .child(
                    div()
                        .text_size(t.s(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(0xf5f5f7))
                        .child(message.to_string()),
                ),
        )
        .into_any_element()
}

/// Computes formatted live playback telemetry fields shared by X-Ray (`Akış Bilgisi`) and
/// the standalone `Ctrl+Shift+I` non-blocking top-left overlay.
struct FormattedTelemetrySnapshot {
    resolution: String,
    video_codec: String,
    hw_decoder: String,
    fps_line: String,
    dropped_frames: i64,
    color_space: String,
    audio_line: String,
    cache_line: String,
    shader_line: String,
    shader_chips: Vec<String>,
    sub_line: String,
}

fn build_telemetry_snapshot(app: &AetherApp) -> FormattedTelemetrySnapshot {
    let mpv = &app.mpv_state;
    let lt = &app.live_telemetry;

    let resolution = if mpv.width > 0 && mpv.height > 0 {
        format!("{}x{}", mpv.width, mpv.height)
    } else if let Some(ref f) = app.active_video_frame {
        format!("{}x{}", f.width, f.height)
    } else {
        "Hazır".to_string()
    };

    let base_vcodec = friendly_video_codec(mpv.video_codec.as_deref())
        .map(|c| {
            if c == "LIBMPV" && app.demo_player_mode.is_some() {
                "HEVC".to_string()
            } else {
                c
            }
        })
        .unwrap_or_else(|| "\u{2014}".to_string());
    let video_codec = match format_telemetry_bitrate_bps(lt.video_bitrate_bps) {
        Some(br) => format!("{base_vcodec} · {br}"),
        None => base_vcodec,
    };

    let vo_clean = if !mpv.vo_backend.trim().is_empty() {
        mpv.vo_backend.clone()
    } else if app.is_gpu_direct_surface() {
        "gpu-next (d3d11)".to_string()
    } else {
        "libmpv (SW)".to_string()
    };
    let hwdec_clean = if !mpv.hwdec_active.trim().is_empty() && mpv.hwdec_active != "no" {
        mpv.hwdec_active.clone()
    } else if app.is_gpu_direct_surface() {
        "d3d11va / auto".to_string()
    } else {
        "SW".to_string()
    };
    let hw_decoder = format!("{hwdec_clean} · {vo_clean}");

    let vfps = if mpv.video_fps > 0.5 {
        Some(mpv.video_fps)
    } else if mpv.render_fps > 0.5 {
        Some(mpv.render_fps)
    } else {
        None
    };
    let dfps = if lt.display_fps > 1.0 {
        Some(lt.display_fps)
    } else if mpv.render_fps > 0.5 && mpv.video_fps > 0.5 {
        Some(mpv.render_fps)
    } else {
        None
    };
    let fps_line = match (vfps, dfps) {
        (Some(v), Some(d)) => format!("{v:.2} / {d:.1} Hz"),
        (Some(v), None) => format!("{v:.2} fps"),
        (None, Some(d)) => format!("\u{2014} / {d:.1} Hz"),
        (None, None) => "Hazır".to_string(),
    };

    let color_space = format_telemetry_color_space(lt);

    let acodec_base = friendly_audio_codec(mpv.audio_codec.as_deref()).unwrap_or_else(|| {
        if app.demo_player_mode.is_some() {
            "EAC3".to_string()
        } else {
            "\u{2014}".to_string()
        }
    });
    let mut audio_parts = vec![acodec_base];
    if let Some(ch) = format_audio_channels_label(lt.audio_channels) {
        audio_parts.push(ch);
    }
    if lt.audio_samplerate > 0 {
        let khz = lt.audio_samplerate as f64 / 1000.0;
        if khz.fract().abs() < 0.05 {
            audio_parts.push(format!("{khz:.0} kHz"));
        } else {
            audio_parts.push(format!("{khz:.1} kHz"));
        }
    }
    let audio_line = audio_parts.join(" · ");

    let cache_line = if app.now_playing_offline_id.is_some() {
        "Yerel Dosya (0ms)".to_string()
    } else {
        let dur_str = if lt.demuxer_cache_duration.is_finite() && lt.demuxer_cache_duration > 0.05 {
            format!("{:.1} sn", lt.demuxer_cache_duration)
        } else {
            "0.0 sn".to_string()
        };
        let speed_str = format_telemetry_speed_bps(lt.cache_speed_bps);
        format!("{dur_str} · {speed_str}")
    };

    let shader_line = format!(
        "{} · {}",
        mpv.shader_profile.label_tr(),
        format_speed_label(mpv.speed)
    );
    let shader_chips: Vec<String> = mpv
        .active_shader_names
        .iter()
        .map(|s| s.strip_suffix(".glsl").unwrap_or(s).to_string())
        .collect();

    let sub_src = active_subtitle_badge_label(app).unwrap_or_else(|| "Kapalı".to_string());
    let delay_str = if mpv.sub_delay.is_finite() && mpv.sub_delay.abs() >= 0.005 {
        format!("{:+.2}s", mpv.sub_delay)
    } else {
        "0.0s".to_string()
    };
    let sub_line = format!("{sub_src} ({delay_str})");

    FormattedTelemetrySnapshot {
        resolution,
        video_codec,
        hw_decoder,
        fps_line,
        dropped_frames: mpv.dropped_frames,
        color_space,
        audio_line,
        cache_line,
        shader_line,
        shader_chips,
        sub_line,
    }
}

/// Standalone non-blocking top-left frosted `Akış & Codec Bilgisi` overlay (`Ctrl+Shift+I`).
/// Stays pinned cleanly during playback even when the full Cinema HUD auto-hides.
fn render_telemetry_hud_overlay(
    app: &AetherApp,
    hud_visible: bool,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let snap = build_telemetry_snapshot(app);
    let top_offset = if hud_visible { t.s(86.0) } else { t.s(24.0) };
    let left_offset = if app.xray_open { t.s(398.0) } else { t.s(24.0) };

    div()
        .id("cinema-telemetry-hud-overlay")
        .absolute()
        .left(left_offset)
        .top(top_offset)
        .w(t.s(302.0))
        .max_w(gpui::relative(0.42))
        .rounded(px(14.0))
        .bg(rgba(0x0b0d12db))
        .border_1()
        .border_color(rgba(0xffffff1a))
        .shadow(t.modal_shadow())
        .overflow_hidden()
        .flex()
        .flex_col()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
            }),
        )
        .child(
            div()
                .px(t.s(13.0))
                .py(t.s(9.0))
                .border_b_1()
                .border_color(rgba(0xffffff12))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(t.s(8.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(t.accent))
                        .child(
                            div()
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(0xf5f5f7))
                                .child("Akış & Codec Bilgisi"),
                        ),
                )
                .child(
                    cinema_icon_btn(
                        "cinema-telemetry-hud-close",
                        t.s(22.0),
                        false,
                        icon_close(t.s(10.5), rgba(0xf5f5f7a6)),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_telemetry_hud(cx);
                    })),
                ),
        )
        .child(
            div()
                .px(t.s(13.0))
                .py(t.s(9.0))
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(telemetry_row("Çözünürlük", snap.resolution, t))
                .child(telemetry_row("Video Codec", snap.video_codec, t))
                .child(telemetry_row("HW / Motor", snap.hw_decoder, t))
                .child(telemetry_row("Video / Ekran", snap.fps_line, t))
                .child(telemetry_row(
                    "Düşen Kare",
                    snap.dropped_frames.to_string(),
                    t,
                ))
                .child(telemetry_row("Renk / Gamma", snap.color_space, t))
                .child(telemetry_row("Ses", snap.audio_line, t))
                .child(telemetry_row("Önbellek / Hız", snap.cache_line, t))
                .child(telemetry_row("Shader / Hız", snap.shader_line, t))
                .child(telemetry_row("Altyazı", snap.sub_line, t)),
        )
        .into_any_element()
}

// ============================================================================
// LAYER 3: ZERO-NESTED-BOX FROSTED GLASS DRAWERS & UNIFIED SETTINGS POPOVER
// ============================================================================

/// Prime Video X-Ray 2-Tab Overlay (`w: 364px`, `left: 24px, top: 84px`).
/// Tab 1 (`Sahne & Trivia`): Cast, Director, Synopsis & top 4 spoiler-free Turkish IMDb Trivia.
/// Tab 2 (`Akış Bilgisi`): Live codec, HW decoder, FPS, color space, cache, shader & pin-to-screen toggle.
fn render_xray_overlay(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let meta = app
        .now_playing_meta
        .as_ref()
        .or(app.detail_meta.as_ref())
        .or(app.home_bundle.hero.as_ref());

    let mut facts: Vec<String> = Vec::new();
    if let Some(m) = meta {
        if let Some(y) = m.year.as_ref().or(m.release_info.as_ref()) {
            if !y.trim().is_empty() {
                facts.push(y.trim().to_string());
            }
        }
        if let Some(rt) = m.runtime.as_ref() {
            let formatted = format_runtime_tr(rt);
            if !formatted.is_empty() {
                facts.push(formatted);
            }
        }
        if let Some(imdb) = m.imdb_rating.as_ref() {
            if !imdb.trim().is_empty() {
                facts.push(format!("IMDb {}", imdb.trim()));
            }
        }
    }
    let facts_line = facts.join(" · ");

    let directors: Vec<String> = meta
        .map(|m| {
            m.director
                .iter()
                .map(|d| decode_html_entities(d).trim().to_string())
                .filter(|d| !d.is_empty())
                .collect()
        })
        .unwrap_or_default();

    let active_tab = app.xray_tab;
    let snap = if active_tab == XrayTab::StreamInfo {
        Some(build_telemetry_snapshot(app))
    } else {
        None
    };

    div()
        .id("cinema-xray-card")
        .absolute()
        .left(t.s(24.0))
        .top(t.s(84.0))
        .max_h(t.s(620.0))
        .w(t.s(364.0))
        .max_w(gpui::relative(0.42))
        .rounded(px(16.0))
        .bg(rgba(0x111319eb))
        .border_1()
        .border_color(rgba(0xffffff1a))
        .shadow(t.modal_shadow())
        .overflow_hidden()
        .flex()
        .flex_col()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
            }),
        )
        .on_scroll(cx.listener(|_, _, _, cx| {
            cx.stop_propagation();
        }))
        // Header
        .child(
            div()
                .px(t.s(16.0))
                .py(t.s(11.0))
                .border_b_1()
                .border_color(rgba(0xffffff10))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(8.0))
                        .child(
                            div()
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(0xf5f5f7))
                                .child("X-RAY"),
                        )
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .text_color(rgba(0xf5f5f788))
                                .child(active_tab.label_tr()),
                        ),
                )
                .child(
                    cinema_icon_btn(
                        "cinema-xray-close",
                        t.s(28.0),
                        false,
                        icon_close(t.s(13.0), rgba(0xf5f5f7bf)),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.xray_open = false;
                        cx.notify();
                    })),
                ),
        )
        // 2 Quiet Borderless Underline Tabs (`Sahne & Trivia` | `Akış Bilgisi`)
        .child(
            div()
                .px(t.s(16.0))
                .border_b_1()
                .border_color(rgba(0xffffff12))
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(18.0))
                .children(XrayTab::ALL.iter().map(|&tab| {
                    let is_active = active_tab == tab;
                    div()
                        .id(SharedString::from(format!("cinema-xray-tab-{tab:?}")))
                        .relative()
                        .h(t.s(36.0))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_size(t.s(12.0))
                        .font_weight(if is_active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if is_active {
                            rgb(0xf5f5f7)
                        } else {
                            rgba(0xf5f5f785)
                        })
                        .hover(|s| s.text_color(rgb(0xffffff)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_xray_tab(tab, cx);
                        }))
                        .child(tab.label_tr())
                        .when(is_active, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .right_0()
                                    .bottom_0()
                                    .h(px(2.0))
                                    .rounded_full()
                                    .bg(rgb(0xf5f5f7)),
                            )
                        })
                })),
        )
        // Scrollable Body (Tab-switched)
        .child(
            div()
                .id("cinema-xray-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px(t.s(16.0))
                .py(t.s(14.0))
                .flex()
                .flex_col()
                .gap(t.s(13.0))
                .when(active_tab == XrayTab::SceneTrivia, |body| {
                    body
                        // Title + Episode + Facts
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .text_size(t.s(16.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(0xf5f5f7))
                                        .child(
                                            meta.map(|m| decode_html_entities(&m.name))
                                                .unwrap_or_else(|| "Aktif Oynatma".to_string()),
                                        ),
                                )
                                .when_some(app.now_playing_episode.as_ref(), |el, ep| {
                                    el.child(
                                        div()
                                            .text_size(t.s(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgba(0xf5f5f7cc))
                                            .child(format!(
                                                "S{} E{} · {}",
                                                ep.season,
                                                ep.episode,
                                                decode_html_entities(&ep.title)
                                            )),
                                    )
                                })
                                .when(!facts_line.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .text_size(t.s(11.5))
                                            .text_color(rgba(0xf5f5f78c))
                                            .child(facts_line.clone()),
                                    )
                                }),
                        )
                        // Synopsis
                        .when_some(
                            app.now_playing_episode
                                .as_ref()
                                .and_then(|e| e.overview.as_ref())
                                .or_else(|| meta.and_then(|m| m.description.as_ref())),
                            |el, overview| {
                                let cleaned = decode_html_entities(&app.display_text_tr(overview));
                                el.child(
                                    div()
                                        .text_size(t.s(12.0))
                                        .line_height(t.s(18.0))
                                        .text_color(rgba(0xf5f5f7bf))
                                        .child(truncate_words(&cleaned, 210)),
                                )
                            },
                        )
                        // Clickable Director trigger(s)
                        .when(!directors.is_empty(), |el| {
                            let dir_count = directors.len();
                            el.child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(t.s(4.0))
                                    .child(
                                        div()
                                            .mr(t.s(2.0))
                                            .text_size(t.s(10.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgba(0xf5f5f770))
                                            .child("YÖNETMEN"),
                                    )
                                    .children(directors.iter().enumerate().map(|(idx, dir_name)| {
                                        let click_name = dir_name.clone();
                                        let label = if idx + 1 < dir_count {
                                            format!("{dir_name},")
                                        } else {
                                            dir_name.clone()
                                        };
                                        div()
                                            .id(SharedString::from(format!(
                                                "cinema-xray-director-{idx}"
                                            )))
                                            .px(t.s(6.0))
                                            .py(px(2.0))
                                            .rounded(px(6.0))
                                            .text_size(t.s(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgba(0xf5f5f7e6))
                                            .cursor_pointer()
                                            .hover(|s| {
                                                s.bg(rgba(0xffffff1a)).text_color(rgb(0xffffff))
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.open_person_drawer(click_name.clone(), cx);
                                            }))
                                            .child(label)
                                    })),
                            )
                        })
                        // Clickable borderless cast chips
                        .when_some(meta.filter(|m| !m.cast.is_empty()), |el, m| {
                            el.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(t.s(7.0))
                                    .child(
                                        div()
                                            .text_size(t.s(10.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgba(0xf5f5f770))
                                            .child("OYUNCULAR"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .flex_wrap()
                                            .gap(t.s(5.0))
                                            .children(m.cast.iter().take(8).enumerate().map(
                                                |(idx, member)| {
                                                    let member_name =
                                                        decode_html_entities(&member.name);
                                                    let click_name = member_name.clone();
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "cinema-xray-cast-{idx}"
                                                        )))
                                                        .px(t.s(8.5))
                                                        .py(t.s(4.5))
                                                        .rounded_full()
                                                        .bg(rgba(0xffffff10))
                                                        .text_color(rgba(0xf5f5f7e6))
                                                        .flex()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(t.s(6.0))
                                                        .cursor_pointer()
                                                        .hover(|s| {
                                                            s.bg(rgba(0xffffff22))
                                                                .text_color(rgb(0xffffff))
                                                        })
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.open_person_drawer(
                                                                    click_name.clone(),
                                                                    cx,
                                                                );
                                                            },
                                                        ))
                                                        .child(
                                                            div()
                                                                .w(t.s(18.0))
                                                                .h(t.s(18.0))
                                                                .rounded_full()
                                                                .bg(rgba(0xffffff1a))
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .text_size(t.s(8.5))
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(rgb(0xf5f5f7))
                                                                .child(member.initials.clone()),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_size(t.s(11.0))
                                                                .child(member_name),
                                                        )
                                                },
                                            )),
                                    ),
                            )
                        })
                        // Hairline-divided Spoiler-Free Turkish IMDb Trivia section (top 4)
                        .child(
                            div()
                                .pt(t.s(12.0))
                                .border_t_1()
                                .border_color(rgba(0xffffff12))
                                .flex()
                                .flex_col()
                                .gap(t.s(8.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_size(t.s(10.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgba(0xf5f5f770))
                                                .child("BİLİYOR MUYDUNUZ? · TRIVIA"),
                                        )
                                        .child(
                                            div()
                                                .text_size(t.s(10.0))
                                                .text_color(rgba(0xf5f5f759))
                                                .child("Spoylersiz"),
                                        ),
                                )
                                .child(if app.active_imdb_trivia_loading
                                    && app.active_imdb_trivia.is_none()
                                {
                                    div()
                                        .py(px(4.0))
                                        .text_size(t.s(11.5))
                                        .text_color(rgba(0xf5f5f780))
                                        .child("IMDb sahne arkası bilgileri yükleniyor...")
                                        .into_any_element()
                                } else if let Some(bundle) = app.active_imdb_trivia.as_ref() {
                                    let items: Vec<String> = bundle
                                        .trivia
                                        .iter()
                                        .take(4)
                                        .map(|it| decode_html_entities(it.display_text(false)))
                                        .filter(|s| !s.trim().is_empty())
                                        .collect();
                                    if items.is_empty() {
                                        div()
                                            .py(px(4.0))
                                            .text_size(t.s(11.5))
                                            .text_color(rgba(0xf5f5f778))
                                            .child(
                                                "Bu yapım için spoiler içermeyen trivia kaydı bulunamadı.",
                                            )
                                            .into_any_element()
                                    } else {
                                        let total_triv = items.len();
                                        div()
                                            .flex()
                                            .flex_col()
                                            .children(items.into_iter().enumerate().map(
                                                |(idx, text)| {
                                                    let is_last = idx + 1 == total_triv;
                                                    div()
                                                        .py(t.s(6.5))
                                                        .when(!is_last, |row| {
                                                            row.border_b_1()
                                                                .border_color(rgba(0xffffff0d))
                                                        })
                                                        .flex()
                                                        .flex_row()
                                                        .items_start()
                                                        .gap(t.s(8.0))
                                                        .child(
                                                            div()
                                                                .mt(t.s(6.0))
                                                                .w(px(4.0))
                                                                .h(px(4.0))
                                                                .rounded_full()
                                                                .flex_shrink_0()
                                                                .bg(t.accent),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .text_size(t.s(11.5))
                                                                .line_height(t.s(17.0))
                                                                .text_color(rgba(0xf5f5f7d4))
                                                                .child(truncate_words(&text, 240)),
                                                        )
                                                },
                                            ))
                                            .into_any_element()
                                    }
                                } else {
                                    div()
                                        .py(px(4.0))
                                        .text_size(t.s(11.5))
                                        .text_color(rgba(0xf5f5f778))
                                        .child("Sahne arkası bilgileri bu yapım için hazır değil.")
                                        .into_any_element()
                                }),
                        )
                })
                .when_some(snap, |body, snap| {
                    let hud_pinned = app.telemetry_hud_open;
                    body.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(t.s(7.0))
                            .child(
                                div()
                                    .text_size(t.s(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgba(0xf5f5f770))
                                    .child("CANLI AKIŞ & CODEC TELEMETRİSİ"),
                            )
                            .child(telemetry_row("Çözünürlük", snap.resolution, t))
                            .child(telemetry_row("Video Codec", snap.video_codec, t))
                            .child(telemetry_row("Donanım Çözücü", snap.hw_decoder, t))
                            .child(telemetry_row("Video / Ekran FPS", snap.fps_line, t))
                            .child(telemetry_row(
                                "Düşen Kare",
                                snap.dropped_frames.to_string(),
                                t,
                            ))
                            .child(telemetry_row("Renk / Gamma", snap.color_space, t))
                            .child(telemetry_row("Ses", snap.audio_line, t))
                            .child(telemetry_row("Önbellek / Hız", snap.cache_line, t))
                            .child(telemetry_row("Shader / Hız", snap.shader_line, t))
                            .child(telemetry_row("Altyazı / Gecikme", snap.sub_line, t))
                            .child(if snap.shader_chips.is_empty() {
                                telemetry_row("Aktif GLSL", "Yok (Doğal)".to_string(), t)
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .pt(px(2.0))
                                    .child(
                                        div()
                                            .text_size(t.s(11.0))
                                            .text_color(rgba(0xf5f5f780))
                                            .child("Aktif GLSL"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .flex_wrap()
                                            .gap(px(5.0))
                                            .children(snap.shader_chips.into_iter().map(|chip| {
                                                div()
                                                    .px(t.s(7.5))
                                                    .py(px(2.5))
                                                    .rounded(px(5.0))
                                                    .bg(rgba(0xffffff12))
                                                    .text_size(t.s(10.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(rgba(0xf5f5f7e6))
                                                    .child(chip)
                                            })),
                                    )
                                    .into_any_element()
                            })
                            // Pin-to-screen toggle CTA (`Ekrana Sabitle (Ctrl+Shift+I)`)
                            .child(
                                div()
                                    .pt(t.s(10.0))
                                    .mt(t.s(4.0))
                                    .border_t_1()
                                    .border_color(rgba(0xffffff12))
                                    .child(
                                        div()
                                            .id("cinema-xray-pin-telemetry-btn")
                                            .w_full()
                                            .h(t.s(36.0))
                                            .px(t.s(12.0))
                                            .rounded(px(9.0))
                                            .bg(if hud_pinned {
                                                rgb(0xf5f5f7)
                                            } else {
                                                rgba(0xffffff14)
                                            })
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .justify_center()
                                            .gap(t.s(7.0))
                                            .text_size(t.s(12.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(if hud_pinned {
                                                rgb(0x09090c)
                                            } else {
                                                rgb(0xf5f5f7)
                                            })
                                            .cursor_pointer()
                                            .hover(move |s| {
                                                if hud_pinned {
                                                    s.bg(rgb(0xffffff))
                                                } else {
                                                    s.bg(rgba(0xffffff24))
                                                }
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_telemetry_hud(cx);
                                            }))
                                            .child(icon_pin(
                                                t.s(13.0),
                                                if hud_pinned {
                                                    rgb(0x09090c)
                                                } else {
                                                    rgb(0xf5f5f7)
                                                },
                                            ))
                                            .child(if hud_pinned {
                                                "Ekrandan Kaldır (Ctrl+Shift+I)"
                                            } else {
                                                "Ekrana Sabitle (Ctrl+Shift+I)"
                                            }),
                                    ),
                            ),
                    )
                }),
        )
        .into_any_element()
}

/// Unified Apple x Vidstack Layered `Ayarlar` Popover (`w: 316px`, `right: 24px, bottom: 92px`).
/// Consolidates Speed, Audio Track, GPU Shader (all 5 profiles), Video Zoom & X-Ray toggle.
fn render_settings_popover(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let page = if app.player_settings_open {
        app.player_settings_page
    } else if app.shader_popover_open {
        PlayerSettingsPage::Shader
    } else {
        PlayerSettingsPage::Audio
    };

    div()
        .id("cinema-settings-popover")
        .absolute()
        .right(t.s(24.0))
        .bottom(t.s(92.0))
        .w(t.s(316.0))
        .max_w(gpui::relative(0.92))
        .rounded(px(16.0))
        .bg(rgba(0x111319eb))
        .border_1()
        .border_color(rgba(0xffffff1a))
        .shadow(t.modal_shadow())
        .overflow_hidden()
        .flex()
        .flex_col()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
            }),
        )
        .on_scroll(cx.listener(|_, _, _, cx| {
            cx.stop_propagation();
        }))
        .child(match page {
            PlayerSettingsPage::Root if sleep_timer_subpage_open() => {
                render_settings_sleep_timer_page(app, t, cx)
            }
            PlayerSettingsPage::Root => render_settings_root_page(app, t, cx),
            PlayerSettingsPage::Speed => render_settings_speed_page(app, t, cx),
            PlayerSettingsPage::Audio => render_settings_audio_page(app, t, cx),
            PlayerSettingsPage::Shader => render_settings_shader_page(app, t, cx),
            PlayerSettingsPage::Display => render_settings_display_page(app, t, cx),
        })
        .into_any_element()
}

fn render_settings_subpage_header(
    page: PlayerSettingsPage,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    div()
        .id("cinema-settings-back")
        .h(t.s(42.0))
        .px(t.s(12.0))
        .border_b_1()
        .border_color(rgba(0xffffff12))
        .flex()
        .flex_row()
        .items_center()
        .gap(t.s(7.0))
        .cursor_pointer()
        .hover(|s| s.bg(rgba(0xffffff10)))
        .on_click(cx.listener(|this, _, _, cx| {
            this.set_player_settings_page(PlayerSettingsPage::Root, cx);
        }))
        .child(icon_chevron_left(t.s(14.0), rgba(0xf5f5f7cc)))
        .child(
            div()
                .text_size(t.s(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(0xf5f5f7))
                .child(page.label_tr()),
        )
        .into_any_element()
}

fn render_settings_root_page(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let mpv = &app.mpv_state;
    let speed_val = format_speed_label(mpv.speed);

    let audio_base = if mpv.muted {
        "Sessiz".to_string()
    } else if let Some(tr) = mpv
        .audio_tracks()
        .into_iter()
        .find(|tr| mpv.active_aid == Some(tr.id) || tr.selected)
    {
        let lang = tr
            .lang
            .as_deref()
            .map(str::to_uppercase)
            .unwrap_or_else(|| "SES".to_string());
        if let Some(codec) = friendly_audio_codec(tr.codec.as_deref()) {
            format!("{lang} · {codec}")
        } else {
            lang
        }
    } else if let Some(ac) = friendly_audio_codec(mpv.audio_codec.as_deref()) {
        ac
    } else {
        "Varsayılan".to_string()
    };
    let audio_val =
        format_settings_audio_summary(audio_base, mpv.night_mode_audio, mpv.audio_delay);

    let shader_val = mpv.shader_profile.short_label_tr().to_string();
    let display_val = app.video_zoom_mode.label_tr().to_string();
    let sleep_active = app.sleep_timer_mode != SleepTimerMode::Off;
    let sleep_val =
        format_sleep_timer_badge(app.sleep_timer_mode, app.sleep_timer_remaining_secs());

    let rows: [(&str, &str, String, PlayerSettingsPage); 4] = [
        ("cinema-settings-row-speed", "Hız", speed_val, PlayerSettingsPage::Speed),
        (
            "cinema-settings-row-audio",
            "Ses Kanalı",
            audio_val,
            PlayerSettingsPage::Audio,
        ),
        (
            "cinema-settings-row-shader",
            "GPU Shader",
            shader_val,
            PlayerSettingsPage::Shader,
        ),
        (
            "cinema-settings-row-display",
            "Görüntü & Bilgi",
            display_val,
            PlayerSettingsPage::Display,
        ),
    ];

    div()
        .py(t.s(5.0))
        .flex()
        .flex_col()
        .children(rows.into_iter().map(|(id, label, value, target)| {
            div()
                .id(id)
                .h(t.s(44.0))
                .px(t.s(14.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(t.s(10.0))
                .cursor_pointer()
                .hover(|s| s.bg(rgba(0xffffff12)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    set_sleep_timer_subpage_open(false);
                    this.set_player_settings_page(target, cx);
                }))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(t.s(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(0xf5f5f7))
                        .child(label),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(6.0))
                        .min_w_0()
                        .child(
                            div()
                                .text_size(t.s(12.0))
                                .text_color(rgba(0xf5f5f78c))
                                .truncate()
                                .child(value),
                        )
                        .child(icon_chevron_right(t.s(13.0), rgba(0xf5f5f766))),
                )
        }))
        .child(
            div()
                .id("cinema-settings-row-sleep-timer")
                .h(t.s(44.0))
                .px(t.s(14.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(t.s(10.0))
                .cursor_pointer()
                .hover(|s| s.bg(rgba(0xffffff12)))
                .on_click(cx.listener(|_this, _, _, cx| {
                    set_sleep_timer_subpage_open(true);
                    cx.notify();
                }))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(t.s(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(0xf5f5f7))
                        .child("Uyku Zamanlayıcısı"),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(6.0))
                        .min_w_0()
                        .when(sleep_active, |row| {
                            row.child(
                                div()
                                    .flex_shrink_0()
                                    .w(px(5.5))
                                    .h(px(5.5))
                                    .rounded_full()
                                    .bg(rgba(0xf59e0bff)),
                            )
                        })
                        .child(
                            div()
                                .text_size(t.s(12.0))
                                .font_weight(if sleep_active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if sleep_active {
                                    rgb(0xf5f5f7)
                                } else {
                                    rgba(0xf5f5f78c)
                                })
                                .truncate()
                                .child(sleep_val),
                        )
                        .child(icon_chevron_right(t.s(13.0), rgba(0xf5f5f766))),
                ),
        )
        .into_any_element()
}

fn render_settings_sleep_timer_page(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let options: [(&str, &str, SleepTimerMode); 6] = [
        ("cinema-sleep-opt-off", "Kapalı", SleepTimerMode::Off),
        ("cinema-sleep-opt-15", "15 dk", SleepTimerMode::Minutes(15)),
        ("cinema-sleep-opt-30", "30 dk", SleepTimerMode::Minutes(30)),
        ("cinema-sleep-opt-45", "45 dk", SleepTimerMode::Minutes(45)),
        ("cinema-sleep-opt-60", "60 dk", SleepTimerMode::Minutes(60)),
        (
            "cinema-sleep-opt-eof",
            "Bölüm Sonunda Durdur",
            SleepTimerMode::EndOfEpisode,
        ),
    ];
    let sleep_active = app.sleep_timer_mode != SleepTimerMode::Off;
    let live_badge =
        format_sleep_timer_badge(app.sleep_timer_mode, app.sleep_timer_remaining_secs());

    div()
        .flex()
        .flex_col()
        .child(
            div()
                .id("cinema-settings-sleep-back")
                .h(t.s(42.0))
                .px(t.s(12.0))
                .border_b_1()
                .border_color(rgba(0xffffff12))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(t.s(8.0))
                .cursor_pointer()
                .hover(|s| s.bg(rgba(0xffffff10)))
                .on_click(cx.listener(|_this, _, _, cx| {
                    set_sleep_timer_subpage_open(false);
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(7.0))
                        .child(icon_chevron_left(t.s(14.0), rgba(0xf5f5f7cc)))
                        .child(
                            div()
                                .text_size(t.s(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(0xf5f5f7))
                                .child("Uyku Zamanlayıcısı"),
                        ),
                )
                .when(sleep_active, |hdr| {
                    hdr.child(
                        div()
                            .px(t.s(8.0))
                            .py(px(2.0))
                            .rounded_full()
                            .bg(rgba(0xf59e0b22))
                            .text_size(t.s(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgba(0xfcd34dff))
                            .child(live_badge.clone()),
                    )
                }),
        )
        .child(
            div()
                .py(t.s(4.0))
                .flex()
                .flex_col()
                .children(options.into_iter().map(|(id, label, mode)| {
                    let active = app.sleep_timer_mode == mode;
                    div()
                        .id(id)
                        .h(t.s(40.0))
                        .px(t.s(14.0))
                        .bg(if active {
                            rgba(0xffffff12)
                        } else {
                            rgba(0x00000000)
                        })
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xffffff16)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_sleep_timer(mode, cx);
                        }))
                        .child(
                            div()
                                .text_size(t.s(12.5))
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if active {
                                    rgb(0xffffff)
                                } else {
                                    rgba(0xf5f5f7d4)
                                })
                                .child(label),
                        )
                        .when(active, |row| {
                            row.child(icon_check(t.s(14.0), rgb(0xffffff)))
                        })
                })),
        )
        .when(sleep_active, |col| {
            col.child(div().h(px(1.0)).w_full().bg(rgba(0xffffff12)))
                .child(
                    div()
                        .px(t.s(14.0))
                        .py(t.s(9.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(t.s(8.0))
                        .child(
                            div()
                                .text_size(t.s(11.0))
                                .text_color(rgba(0xf5f5f78c))
                                .child(format!("Kalan: {live_badge}")),
                        )
                        .child(
                            div()
                                .id("cinema-sleep-page-extend")
                                .px(t.s(9.5))
                                .py(px(4.0))
                                .rounded_full()
                                .bg(rgba(0xffffff16))
                                .text_size(t.s(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(0xf5f5f7))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xffffff28)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.extend_sleep_timer_15m(cx);
                                }))
                                .child("+15 dk"),
                        ),
                )
        })
        .into_any_element()
}

fn render_settings_speed_page(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let cur_x100 = (app.mpv_state.speed * 100.0).round() as i32;
    let speeds: [(f64, i32, &str); 5] = [
        (0.75, 75, "0.75x"),
        (1.0, 100, "1.0x (Normal)"),
        (1.25, 125, "1.25x"),
        (1.5, 150, "1.5x"),
        (2.0, 200, "2.0x"),
    ];

    div()
        .flex()
        .flex_col()
        .child(render_settings_subpage_header(
            PlayerSettingsPage::Speed,
            t,
            cx,
        ))
        .child(
            div()
                .py(t.s(4.0))
                .flex()
                .flex_col()
                .children(speeds.into_iter().map(|(rate, key, label)| {
                    let active = (cur_x100 - key).abs() <= 3;
                    div()
                        .id(SharedString::from(format!("cinema-speed-opt-{key}")))
                        .h(t.s(40.0))
                        .px(t.s(14.0))
                        .bg(if active {
                            rgba(0xffffff12)
                        } else {
                            rgba(0x00000000)
                        })
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xffffff16)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.mpv_set_speed(rate, cx);
                        }))
                        .child(
                            div()
                                .text_size(t.s(12.5))
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if active {
                                    rgb(0xffffff)
                                } else {
                                    rgba(0xf5f5f7d4)
                                })
                                .child(label),
                        )
                        .when(active, |row| {
                            row.child(icon_check(t.s(14.0), rgb(0xffffff)))
                        })
                })),
        )
        .into_any_element()
}

fn render_settings_audio_page(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let mpv = &app.mpv_state;
    let audio_tracks = mpv.audio_tracks();
    let night_mode_active = mpv.night_mode_audio;
    let delay_ms = if mpv.audio_delay.is_finite() {
        (mpv.audio_delay * 1000.0).round() as i64
    } else {
        0
    };
    let delay_nonzero = delay_ms != 0;
    let delay_label = format_audio_delay_label(mpv.audio_delay);

    div()
        .flex()
        .flex_col()
        .child(render_settings_subpage_header(
            PlayerSettingsPage::Audio,
            t,
            cx,
        ))
        .child(
            div()
                .id("cinema-audio-list")
                .max_h(t.s(200.0))
                .overflow_y_scroll()
                .py(t.s(4.0))
                .flex()
                .flex_col()
                .when(audio_tracks.is_empty(), |el| {
                    el.child(
                        div()
                            .px(t.s(14.0))
                            .py(t.s(12.0))
                            .text_size(t.s(12.0))
                            .text_color(rgba(0xf5f5f780))
                            .child("Varsayılan tek ses akışı etkin."),
                    )
                })
                .children(audio_tracks.into_iter().map(|tr| {
                    let aid = tr.id;
                    let selected = mpv.active_aid == Some(aid) || tr.selected;
                    let lang = tr
                        .lang
                        .as_deref()
                        .map(str::to_uppercase)
                        .unwrap_or_else(|| "SES".to_string());
                    let title = tr
                        .title
                        .clone()
                        .unwrap_or_else(|| format!("Parça #{aid}"));
                    let codec = friendly_audio_codec(tr.codec.as_deref()).unwrap_or_default();
                    let label = if codec.is_empty() {
                        format!("{lang} · {title}")
                    } else {
                        format!("{lang} · {title} · {codec}")
                    };

                    div()
                        .id(SharedString::from(format!("cinema-audio-track-{aid}")))
                        .min_h(t.s(40.0))
                        .px(t.s(14.0))
                        .py(t.s(8.0))
                        .bg(if selected {
                            rgba(0xffffff12)
                        } else {
                            rgba(0x00000000)
                        })
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(t.s(8.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xffffff16)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.mpv_select_audio_track(Some(aid), cx);
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(t.s(12.5))
                                .font_weight(if selected {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if selected {
                                    rgb(0xffffff)
                                } else {
                                    rgba(0xf5f5f7d4)
                                })
                                .child(label),
                        )
                        .when(selected, |row| {
                            row.child(icon_check(t.s(14.0), rgb(0xffffff)))
                        })
                })),
        )
        // Hairline divider before Night Mode DRC row
        .child(div().h(px(1.0)).w_full().bg(rgba(0xffffff12)))
        .child(
            div()
                .id("cinema-audio-night-mode")
                .px(t.s(14.0))
                .py(t.s(9.0))
                .bg(if night_mode_active {
                    rgba(0xffffff12)
                } else {
                    rgba(0x00000000)
                })
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(t.s(10.0))
                .cursor_pointer()
                .hover(|s| s.bg(rgba(0xffffff16)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.mpv_toggle_night_mode_audio(cx);
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(t.s(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if night_mode_active {
                                    rgb(0xffffff)
                                } else {
                                    rgb(0xf5f5f7)
                                })
                                .child("Gece Modu (Ses Dengele)"),
                        )
                        .child(
                            div()
                                .text_size(t.s(10.5))
                                .text_color(rgba(0xf5f5f780))
                                .truncate()
                                .child("Patlama ve diyalog seslerini dengeler"),
                        ),
                )
                .when(night_mode_active, |row| {
                    row.child(icon_check(t.s(14.0), rgb(0xffffff)))
                }),
        )
        // Hairline divider before compact ±50ms Audio Delay stepper
        .child(div().h(px(1.0)).w_full().bg(rgba(0xffffff12)))
        .child(
            div()
                .id("cinema-audio-delay-row")
                .px(t.s(14.0))
                .py(t.s(9.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(t.s(8.0))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(t.s(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(0xf5f5f7))
                        .child("Ses Gecikmesi"),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(4.0))
                        .child(
                            div()
                                .id("cinema-audio-delay-minus")
                                .px(t.s(7.5))
                                .py(t.s(4.0))
                                .rounded(px(6.0))
                                .bg(rgba(0xffffff10))
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgba(0xf5f5f7dc))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xffffff20)).text_color(rgb(0xffffff)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mpv_adjust_audio_delay(-0.050, cx);
                                }))
                                .child("-50ms"),
                        )
                        .child(
                            div()
                                .id("cinema-audio-delay-reset")
                                .min_w(t.s(54.0))
                                .px(t.s(6.0))
                                .py(t.s(4.0))
                                .rounded(px(6.0))
                                .bg(if delay_nonzero {
                                    rgba(0xffffff18)
                                } else {
                                    rgba(0x00000000)
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(t.s(11.0))
                                .font_weight(if delay_nonzero {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if delay_nonzero {
                                    rgb(0xffffff)
                                } else {
                                    rgba(0xf5f5f799)
                                })
                                .cursor_pointer()
                                .hover(move |s| {
                                    s.bg(if delay_nonzero {
                                        rgba(0xffffff28)
                                    } else {
                                        rgba(0xffffff14)
                                    })
                                    .text_color(rgb(0xffffff))
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mpv_reset_audio_delay(cx);
                                }))
                                .child(delay_label),
                        )
                        .child(
                            div()
                                .id("cinema-audio-delay-plus")
                                .px(t.s(7.5))
                                .py(t.s(4.0))
                                .rounded(px(6.0))
                                .bg(rgba(0xffffff10))
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgba(0xf5f5f7dc))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xffffff20)).text_color(rgb(0xffffff)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mpv_adjust_audio_delay(0.050, cx);
                                }))
                                .child("+50ms"),
                        ),
                ),
        )
        .child(div().h(px(1.0)).w_full().bg(rgba(0xffffff12)))
        .child(
            div()
                .id("cinema-audio-mute-option")
                .h(t.s(40.0))
                .px(t.s(14.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .cursor_pointer()
                .hover(|s| s.bg(rgba(0xffffff12)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.mpv_toggle_mute(cx);
                }))
                .child(
                    div()
                        .text_size(t.s(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if mpv.muted {
                            t.status_err
                        } else {
                            rgba(0xf5f5f7bf)
                        })
                        .child(if mpv.muted {
                            "Sesi Aç (M)"
                        } else {
                            "Sesi Kapat (M)"
                        }),
                )
                .when(mpv.muted, |row| {
                    row.child(icon_check(t.s(13.0), t.status_err))
                }),
        )
        .into_any_element()
}

fn render_settings_shader_page(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let mpv = &app.mpv_state;
    let vo_lbl = if !mpv.vo_backend.trim().is_empty() {
        mpv.vo_backend.clone()
    } else if app.is_gpu_direct_surface() {
        "gpu-next".to_string()
    } else {
        "libmpv-sw".to_string()
    };
    let fps_lbl = if mpv.render_fps > 0.5 {
        format!("{:.0} fps", mpv.render_fps)
    } else if mpv.video_fps > 0.5 {
        format!("{:.0} fps", mpv.video_fps)
    } else {
        "60 fps".to_string()
    };
    let footer_text = if mpv.active_shader_names.is_empty() {
        format!("vo={vo_lbl} · {fps_lbl}")
    } else {
        format!(
            "vo={vo_lbl} · {fps_lbl} · {}",
            mpv.active_shader_names.join(" + ")
        )
    };

    div()
        .id("cinema-shader-popover")
        .flex()
        .flex_col()
        .child(render_settings_subpage_header(
            PlayerSettingsPage::Shader,
            t,
            cx,
        ))
        .child(
            div()
                .py(t.s(4.0))
                .flex()
                .flex_col()
                .children(ShaderProfile::all().iter().map(|&profile| {
                    let active = mpv.shader_profile == profile;
                    div()
                        .id(SharedString::from(format!("cinema-shader-opt-{:?}", profile)))
                        .px(t.s(14.0))
                        .py(t.s(9.0))
                        .bg(if active {
                            rgba(0xffffff12)
                        } else {
                            rgba(0x00000000)
                        })
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(t.s(10.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xffffff16)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.mpv_apply_shader(profile, cx);
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(t.s(6.0))
                                        .child(
                                            div()
                                                .text_size(t.s(12.5))
                                                .font_weight(if active {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::MEDIUM
                                                })
                                                .text_color(if active {
                                                    rgb(0xffffff)
                                                } else {
                                                    rgba(0xf5f5f7dc)
                                                })
                                                .child(profile.label_tr()),
                                        )
                                        .when(profile.uses_glsl_shaders(), |el| {
                                            el.child(
                                                div()
                                                    .text_size(t.s(9.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(rgba(0xf5f5f766))
                                                    .child("GLSL"),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(10.5))
                                        .text_color(rgba(0xf5f5f780))
                                        .truncate()
                                        .child(profile.description_tr()),
                                ),
                        )
                        .when(active, |row| {
                            row.child(icon_check(t.s(14.0), rgb(0xffffff)))
                        })
                })),
        )
        .child(
            div()
                .px(t.s(14.0))
                .py(t.s(9.0))
                .border_t_1()
                .border_color(rgba(0xffffff12))
                .text_size(t.s(10.5))
                .text_color(rgba(0xf5f5f778))
                .truncate()
                .child(footer_text),
        )
        .into_any_element()
}

fn render_settings_display_page(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let mpv = &app.mpv_state;
    let has_chapters = !mpv.chapters.is_empty();
    let bookmarks = app.current_video_bookmarks();
    let (_, effective_duration) = effective_cinema_timeline(app);
    let max_chapter_time = mpv.chapters.iter().map(|c| c.time).fold(0.0_f64, f64::max);
    let max_bm_time = bookmarks
        .iter()
        .map(|b| b.position_sec)
        .fold(0.0_f64, f64::max);
    let chapter_force_hours =
        effective_duration >= 3600.0 || max_chapter_time >= 3600.0 || max_bm_time >= 3600.0;

    div()
        .flex()
        .flex_col()
        .child(render_settings_subpage_header(
            PlayerSettingsPage::Display,
            t,
            cx,
        ))
        .child(
            div()
                .py(t.s(4.0))
                .flex()
                .flex_col()
                .children(VideoZoomMode::ALL.iter().map(|&mode| {
                    let active = app.video_zoom_mode == mode;
                    div()
                        .id(SharedString::from(format!("cinema-zoom-opt-{:?}", mode)))
                        .h(t.s(40.0))
                        .px(t.s(14.0))
                        .bg(if active {
                            rgba(0xffffff12)
                        } else {
                            rgba(0x00000000)
                        })
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xffffff16)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_video_zoom_mode(mode, cx);
                        }))
                        .child(
                            div()
                                .text_size(t.s(12.5))
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if active {
                                    rgb(0xffffff)
                                } else {
                                    rgba(0xf5f5f7d4)
                                })
                                .child(mode.label_tr()),
                        )
                        .when(active, |row| {
                            row.child(icon_check(t.s(14.0), rgb(0xffffff)))
                        })
                })),
        )
        .child(div().h(px(1.0)).w_full().bg(rgba(0xffffff12)))
        .child(
            div()
                .id("cinema-settings-xray-toggle")
                .h(t.s(42.0))
                .px(t.s(14.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(t.s(8.0))
                .cursor_pointer()
                .hover(|s| s.bg(rgba(0xffffff12)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_cinema_xray(cx);
                }))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(7.0))
                        .child(
                            div()
                                .text_size(t.s(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(0xf5f5f7))
                                .child("X-Ray Bilgi Paneli"),
                        )
                        .child(
                            div()
                                .text_size(t.s(10.5))
                                .text_color(rgba(0xf5f5f766))
                                .child("X"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(6.0))
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .text_color(if app.xray_open {
                                    rgb(0xffffff)
                                } else {
                                    rgba(0xf5f5f778)
                                })
                                .child(if app.xray_open { "Aktif" } else { "Kapalı" }),
                        )
                        .when(app.xray_open, |row| {
                            row.child(icon_check(t.s(13.0), rgb(0xffffff)))
                        }),
                ),
        )
        // Clean flat Standalone Live Telemetry HUD toggle row (`Ctrl+Shift+I`)
        .child(
            div()
                .id("cinema-settings-telemetry-hud-toggle")
                .h(t.s(42.0))
                .px(t.s(14.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(t.s(8.0))
                .cursor_pointer()
                .hover(|s| s.bg(rgba(0xffffff12)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_telemetry_hud(cx);
                }))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(7.0))
                        .min_w_0()
                        .child(
                            div()
                                .text_size(t.s(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(0xf5f5f7))
                                .truncate()
                                .child("Akış & Codec Bilgisi"),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(t.s(10.0))
                                .text_color(rgba(0xf5f5f766))
                                .child("Ctrl+Shift+I"),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(6.0))
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .text_color(if app.telemetry_hud_open {
                                    rgb(0xffffff)
                                } else {
                                    rgba(0xf5f5f778)
                                })
                                .child(if app.telemetry_hud_open {
                                    "Aktif"
                                } else {
                                    "Kapalı"
                                }),
                        )
                        .when(app.telemetry_hud_open, |row| {
                            row.child(icon_check(t.s(13.0), rgb(0xffffff)))
                        }),
                ),
        )
        // Clean flat Screenshot action row
        .child(
            div()
                .id("cinema-settings-screenshot-btn")
                .h(t.s(42.0))
                .px(t.s(14.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(t.s(8.0))
                .cursor_pointer()
                .hover(|s| s.bg(rgba(0xffffff12)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.mpv_capture_screenshot(ScreenshotMode::Video, cx);
                }))
                .child(
                    div()
                        .text_size(t.s(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(0xf5f5f7))
                        .child("Ekran Görüntüsü Al"),
                )
                .child(
                    div()
                        .text_size(t.s(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgba(0xf5f5f766))
                        .child("F12"),
                ),
        )
        // Hairline-divided Scene Bookmarks section (`B` / `Shift+B`)
        .when(!app.playing_trailer, |el| {
            el.child(div().h(px(1.0)).w_full().bg(rgba(0xffffff12)))
                .child(
                    div()
                        .px(t.s(14.0))
                        .pt(t.s(9.0))
                        .pb(t.s(5.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(t.s(8.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(icon_bookmark(t.s(12.5), rgba(0xf59e0bf0)))
                                .child(
                                    div()
                                        .text_size(t.s(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgba(0xf5f5f799))
                                        .child("Sahne İşaretleri"),
                                ),
                        )
                        .child(
                            div()
                                .id("cinema-bookmarks-add-btn")
                                .px(t.s(8.0))
                                .py(px(3.5))
                                .rounded(px(6.0))
                                .bg(rgba(0xffffff12))
                                .text_size(t.s(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(0xf5f5f7))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xffffff22)).text_color(rgb(0xffffff)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.add_current_scene_bookmark(cx);
                                }))
                                .child("+ Şu Anı İşaretle (B)"),
                        ),
                )
                .child(if bookmarks.is_empty() {
                    div()
                        .px(t.s(14.0))
                        .pb(t.s(9.0))
                        .text_size(t.s(11.0))
                        .text_color(rgba(0xf5f5f76e))
                        .child("Favori sahnelerini işaretlemek için B tuşuna bas.")
                        .into_any_element()
                } else {
                    div()
                        .id("cinema-bookmarks-list")
                        .max_h(t.s(164.0))
                        .overflow_y_scroll()
                        .pb(t.s(4.0))
                        .flex()
                        .flex_col()
                        .children(bookmarks.iter().enumerate().map(|(idx, bm)| {
                            let ts = format_cinema_timestamp(bm.position_sec, chapter_force_hours);
                            let decoded_lbl = decode_html_entities(bm.label.trim());
                            let label = if decoded_lbl.trim().is_empty() {
                                format!("Sahne · {ts}")
                            } else {
                                decoded_lbl.trim().to_string()
                            };
                            let seek_pos = bm.position_sec;
                            let seek_lbl = label.clone();
                            let seek_ts = ts.clone();
                            let del_id = bm.id.clone();

                            div()
                                .id(SharedString::from(format!("cinema-bm-row-{idx}-{}", bm.id)))
                                .group("bm-row")
                                .min_h(t.s(34.0))
                                .px(t.s(14.0))
                                .py(t.s(5.5))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(t.s(8.0))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xffffff16)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.mpv_seek_abs(seek_pos, cx);
                                    this.show_player_osd(format!("{seek_lbl} · {seek_ts}"), cx);
                                }))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(t.s(8.0))
                                        .child(
                                            div()
                                                .w(px(3.0))
                                                .h(px(10.0))
                                                .rounded_full()
                                                .flex_shrink_0()
                                                .bg(rgba(0xf59e0bf0)),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(t.s(11.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(rgba(0xf5f5f799))
                                                .child(ts),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(t.s(12.0))
                                                .text_color(rgba(0xf5f5f7e6))
                                                .child(label),
                                        ),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "cinema-bm-del-{idx}-{}",
                                            bm.id
                                        )))
                                        .w(t.s(22.0))
                                        .h(t.s(22.0))
                                        .rounded_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .opacity(0.0)
                                        .group_hover("bm-row", |s| s.opacity(1.0))
                                        .hover(|s| s.bg(rgba(0xffffff24)))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|_, _, _, cx| {
                                                cx.stop_propagation();
                                            }),
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.remove_current_scene_bookmark(&del_id, cx);
                                        }))
                                        .child(icon_close(t.s(10.0), rgba(0xf5f5f7bf))),
                                )
                        }))
                        .into_any_element()
                })
        })
        // Hairline-divided Chapters section (ONLY when chapters exist -> zero footprint otherwise)
        .when(has_chapters, |el| {
            el.child(div().h(px(1.0)).w_full().bg(rgba(0xffffff12)))
                .child(
                    div()
                        .px(t.s(14.0))
                        .pt(t.s(9.0))
                        .pb(t.s(5.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(t.s(8.0))
                        .child(
                            div()
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgba(0xf5f5f799))
                                .child("Bölümler (Sahne)"),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(2.0))
                                .child(
                                    div()
                                        .id("cinema-chapters-prev-btn")
                                        .px(t.s(7.0))
                                        .py(px(3.5))
                                        .rounded(px(6.0))
                                        .text_size(t.s(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgba(0xf5f5f7cc))
                                        .cursor_pointer()
                                        .hover(|s| {
                                            s.bg(rgba(0xffffff14)).text_color(rgb(0xffffff))
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.mpv_prev_chapter(cx);
                                        }))
                                        .child("Önceki"),
                                )
                                .child(
                                    div()
                                        .id("cinema-chapters-next-btn")
                                        .px(t.s(7.0))
                                        .py(px(3.5))
                                        .rounded(px(6.0))
                                        .text_size(t.s(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgba(0xf5f5f7cc))
                                        .cursor_pointer()
                                        .hover(|s| {
                                            s.bg(rgba(0xffffff14)).text_color(rgb(0xffffff))
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.mpv_next_chapter(cx);
                                        }))
                                        .child("Sonraki"),
                                ),
                        ),
                )
                .child(
                    div()
                        .id("cinema-chapters-list")
                        .max_h(t.s(200.0))
                        .overflow_y_scroll()
                        .pb(t.s(4.0))
                        .flex()
                        .flex_col()
                        .children(mpv.chapters.iter().enumerate().map(|(idx, ch)| {
                            let is_active = mpv.current_chapter == Some(idx);
                            let ts = format_cinema_timestamp(ch.time, chapter_force_hours);
                            let decoded_title = decode_html_entities(ch.title.trim());
                            let title = if decoded_title.trim().is_empty() {
                                format!("Sahne {}", idx + 1)
                            } else {
                                decoded_title.trim().to_string()
                            };

                            div()
                                .id(SharedString::from(format!("cinema-chapter-row-{idx}")))
                                .min_h(t.s(36.0))
                                .px(t.s(14.0))
                                .py(t.s(6.5))
                                .bg(if is_active {
                                    rgba(0xffffff12)
                                } else {
                                    rgba(0x00000000)
                                })
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(t.s(8.0))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xffffff16)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.mpv_seek_chapter(idx, cx);
                                }))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(t.s(8.0))
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(t.s(11.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(if is_active {
                                                    rgba(0xf5f5f7d4)
                                                } else {
                                                    rgba(0xf5f5f778)
                                                })
                                                .child(ts),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(t.s(12.0))
                                                .font_weight(if is_active {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::NORMAL
                                                })
                                                .text_color(if is_active {
                                                    rgb(0xffffff)
                                                } else {
                                                    rgba(0xf5f5f7d4)
                                                })
                                                .child(title),
                                        ),
                                )
                                .when(is_active, |row| {
                                    row.child(icon_check(t.s(13.5), rgb(0xffffff)))
                                })
                        })),
                )
        })
        .into_any_element()
}

/// In-Player `Bölümler` Drawer (`w: 420px`, `right: 24px, bottom: 92px`, key `E`).
/// Borderless season tabs with 2px white underline + 16:9 `96x54` thumbnails + hairline rows.
fn render_episodes_popover(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let meta = app.now_playing_meta.as_ref().or(app.detail_meta.as_ref());

    let mut seasons: Vec<u32> = if let Some(m) = meta {
        if !m.seasons.is_empty() {
            m.seasons.clone()
        } else {
            m.episodes.iter().map(|e| e.season).collect()
        }
    } else {
        Vec::new()
    };
    seasons.sort_by_key(|&s| if s == 0 { u32::MAX } else { s });
    seasons.dedup();

    let active_season = if seasons.contains(&app.player_episodes_season) {
        app.player_episodes_season
    } else {
        app.now_playing_episode
            .as_ref()
            .map(|ep| ep.season)
            .filter(|s| seasons.contains(s))
            .or_else(|| seasons.first().copied())
            .unwrap_or(1)
    };

    let episodes = meta
        .map(|m| m.episodes_for_season(active_season))
        .unwrap_or_default();
    let series_name = meta
        .map(|m| decode_html_entities(&m.name))
        .unwrap_or_else(|| "Dizi".to_string());
    let series_id = meta.map(|m| m.id.clone());
    let fallback_bg_url = meta.and_then(|m| {
        m.background
            .clone()
            .or_else(|| metahub_background_url(&m.id))
    });
    let has_prev = app.prev_episode_info().is_some();
    let has_next = app.next_episode_info().is_some();
    let active_ep_pair = app
        .now_playing_episode
        .as_ref()
        .map(|ep| (ep.season, ep.episode));
    let total_eps = episodes.len();

    div()
        .id("cinema-episodes-popover")
        .absolute()
        .right(t.s(24.0))
        .bottom(t.s(92.0))
        .w(t.s(420.0))
        .max_w(gpui::relative(0.92))
        .max_h(t.s(540.0))
        .rounded(px(16.0))
        .bg(rgba(0x111319eb))
        .border_1()
        .border_color(rgba(0xffffff1a))
        .shadow(t.modal_shadow())
        .overflow_hidden()
        .flex()
        .flex_col()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
            }),
        )
        .on_scroll(cx.listener(|_, _, _, cx| {
            cx.stop_propagation();
        }))
        // Header: Bölümler + quiet Önceki / Sonraki ghost links + Close
        .child(
            div()
                .px(t.s(16.0))
                .py(t.s(12.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(t.s(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(t.s(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(0xf5f5f7))
                                .child("Bölümler"),
                        )
                        .child(
                            div()
                                .text_size(t.s(11.0))
                                .text_color(rgba(0xf5f5f780))
                                .truncate()
                                .child(format!("{series_name} · {total_eps} bölüm")),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(2.0))
                        .child(
                            div()
                                .id("cinema-episodes-prev-btn")
                                .px(t.s(8.0))
                                .py(px(5.0))
                                .rounded(px(6.0))
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if has_prev {
                                    rgba(0xf5f5f7cc)
                                } else {
                                    rgba(0xf5f5f73d)
                                })
                                .when(has_prev, |el| {
                                    el.cursor_pointer()
                                        .hover(|s| s.bg(rgba(0xffffff14)).text_color(rgb(0xffffff)))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.play_prev_episode(cx);
                                        }))
                                })
                                .child("Önceki"),
                        )
                        .child(
                            div()
                                .id("cinema-episodes-next-btn")
                                .px(t.s(8.0))
                                .py(px(5.0))
                                .rounded(px(6.0))
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if has_next {
                                    rgba(0xf5f5f7cc)
                                } else {
                                    rgba(0xf5f5f73d)
                                })
                                .when(has_next, |el| {
                                    el.cursor_pointer()
                                        .hover(|s| s.bg(rgba(0xffffff14)).text_color(rgb(0xffffff)))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.play_next_episode(cx);
                                        }))
                                })
                                .child("Sonraki"),
                        )
                        .child(
                            cinema_icon_btn(
                                "cinema-episodes-close",
                                t.s(28.0),
                                false,
                                icon_close(t.s(13.0), rgba(0xf5f5f7bf)),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_player_popovers(cx);
                            })),
                        ),
                ),
        )
        // Borderless season tabs with 2px white bottom underline
        .when(!seasons.is_empty(), |el| {
            el.child(
                div()
                    .px(t.s(16.0))
                    .border_b_1()
                    .border_color(rgba(0xffffff12))
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(t.s(14.0))
                    .children(seasons.into_iter().map(|s| {
                        let selected = s == active_season;
                        let label = if s == 0 {
                            "Özel".to_string()
                        } else {
                            format!("Sezon {s}")
                        };
                        div()
                            .id(SharedString::from(format!("cinema-ep-season-{s}")))
                            .pt(t.s(4.0))
                            .pb(t.s(8.0))
                            .relative()
                            .text_size(t.s(12.0))
                            .font_weight(if selected {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if selected {
                                rgb(0xffffff)
                            } else {
                                rgba(0xf5f5f778)
                            })
                            .cursor_pointer()
                            .hover(|st| st.text_color(rgb(0xf5f5f7)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_player_episodes_season(s, cx);
                            }))
                            .child(label)
                            .when(selected, |tab| {
                                tab.child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .right_0()
                                        .bottom_0()
                                        .h(px(2.0))
                                        .rounded_full()
                                        .bg(rgb(0xffffff)),
                                )
                            })
                    })),
            )
        })
        // Scrollable episode list with 16:9 thumbnails & hairline dividers (ZERO row borders)
        .child(
            div()
                .id("cinema-episodes-list")
                .w_full()
                .max_h(t.s(420.0))
                .pb(t.s(6.0))
                .overflow_y_scroll()
                .track_scroll(&app.player_episodes_scroll)
                .flex()
                .flex_col()
                .when(episodes.is_empty(), |el| {
                    el.child(
                        div()
                            .px(t.s(16.0))
                            .py(t.s(18.0))
                            .text_size(t.s(12.0))
                            .text_color(rgba(0xf5f5f780))
                            .child("Bu sezon için bölüm bilgisi bulunamadı."),
                    )
                })
                .children(episodes.into_iter().enumerate().map(|(idx, ep)| {
                    let ep_season = ep.season;
                    let ep_num = ep.episode;
                    let is_active = active_ep_pair == Some((ep_season, ep_num));
                    let is_watched = series_id
                        .as_deref()
                        .map(|id| app.library.is_episode_watched(id, ep_season, ep_num))
                        .unwrap_or(false);
                    let is_last = idx + 1 == total_eps;
                    let ep_title = decode_html_entities(&ep.title);
                    let thumb_url = ep
                        .thumbnail
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let fallback_bg = fallback_bg_url.clone();
                    let tr_overview = ep
                        .overview
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|ov| {
                            truncate_words(&decode_html_entities(&app.display_text_tr(ov)), 96)
                        });

                    div()
                        .id(SharedString::from(format!(
                            "cinema-ep-row-{ep_season}-{ep_num}"
                        )))
                        .px(t.s(14.0))
                        .py(t.s(10.0))
                        .bg(if is_active {
                            rgba(0xffffff0f)
                        } else {
                            rgba(0x00000000)
                        })
                        .when(!is_last, |row| {
                            row.border_b_1().border_color(rgba(0xffffff0d))
                        })
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(12.0))
                        .cursor_pointer()
                        .hover(move |s| {
                            s.bg(if is_active {
                                rgba(0xffffff16)
                            } else {
                                rgba(0xffffff10)
                            })
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.play_episode_from_player(ep_season, ep_num, cx);
                        }))
                        // 16:9 Episode Thumbnail (96x54px, graceful fallback)
                        .child({
                            let ep_label_sz = t.s(11.5);
                            let make_fallback = {
                                let fb_bg = fallback_bg.clone();
                                move || {
                                    let badge_overlay = div()
                                        .absolute()
                                        .inset_0()
                                        .bg(rgba(0x09090c66))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(ep_label_sz)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgba(0xf5f5f7d9))
                                        .child(format!("E{ep_num}"));

                                    if let Some(ref bg_url) = fb_bg {
                                        div()
                                            .relative()
                                            .size_full()
                                            .bg(rgb(0x181b24))
                                            .child(
                                                img(bg_url.clone())
                                                    .size_full()
                                                    .object_fit(ObjectFit::Cover)
                                                    .opacity(0.45)
                                                    .with_fallback(move || {
                                                        div()
                                                            .size_full()
                                                            .bg(rgb(0x181b24))
                                                            .into_any_element()
                                                    }),
                                            )
                                            .child(badge_overlay)
                                            .into_any_element()
                                    } else {
                                        div()
                                            .relative()
                                            .size_full()
                                            .bg(rgb(0x181b24))
                                            .child(badge_overlay)
                                            .into_any_element()
                                    }
                                }
                            };

                            div()
                                .relative()
                                .w(t.s(96.0))
                                .h(t.s(54.0))
                                .flex_shrink_0()
                                .rounded(px(8.0))
                                .overflow_hidden()
                                .bg(rgb(0x181b24))
                                .flex()
                                .items_center()
                                .justify_center()
                                .map(|thumb| {
                                    if let Some(url) = thumb_url {
                                        let on_loading = make_fallback.clone();
                                        let on_error = make_fallback;
                                        thumb.child(
                                            img(url)
                                                .size_full()
                                                .object_fit(ObjectFit::Cover)
                                                .with_loading(move || on_loading())
                                                .with_fallback(move || on_error()),
                                        )
                                    } else {
                                        thumb.child(make_fallback())
                                    }
                                })
                        })
                        // Editorial Episode Info beside thumbnail
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(t.s(8.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(t.s(13.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(if is_active {
                                                    rgb(0xffffff)
                                                } else {
                                                    rgb(0xf5f5f7)
                                                })
                                                .child(format!("E{ep_num} · {ep_title}")),
                                        )
                                        .when(is_watched || is_active, |row| {
                                            row.child(
                                                div()
                                                    .flex_shrink_0()
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(t.s(6.0))
                                                    .when(is_watched, |badges| {
                                                        badges.child(
                                                            div()
                                                                .w(t.s(17.0))
                                                                .h(t.s(17.0))
                                                                .rounded_full()
                                                                .bg(rgba(0x10b98124))
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .child(icon_check(
                                                                    t.s(10.5),
                                                                    rgb(0x34d399),
                                                                )),
                                                        )
                                                    })
                                                    .when(is_active, |badges| {
                                                        badges.child(
                                                            div()
                                                                .flex()
                                                                .flex_row()
                                                                .items_center()
                                                                .gap(px(5.0))
                                                                .child(
                                                                    div()
                                                                        .w(px(6.0))
                                                                        .h(px(6.0))
                                                                        .rounded_full()
                                                                        .bg(t.status_ok),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .text_size(t.s(10.5))
                                                                        .font_weight(
                                                                            FontWeight::MEDIUM,
                                                                        )
                                                                        .text_color(rgba(
                                                                            0xf5f5f799,
                                                                        ))
                                                                        .child("Oynatılıyor"),
                                                                ),
                                                        )
                                                    }),
                                            )
                                        }),
                                )
                                .when_some(tr_overview, |row, ov| {
                                    row.child(
                                        div()
                                            .text_size(t.s(11.5))
                                            .text_color(rgba(0xf5f5f78c))
                                            .truncate()
                                            .child(ov),
                                    )
                                }),
                        )
                })),
        )
        .into_any_element()
}

/// In-Player `Kaynaklar` Quick Source Switcher Drawer (`w: 400px`, `right: 24px, bottom: 92px`, key `Q`).
/// Flat hairline-divided rows; active row gets a crisp 2px left `t.accent` bar + quiet right `icon_check`.
fn render_sources_popover(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let total_sources = app.stream_rank.ranked.len();
    let shown_count = total_sources.min(30);
    let active_idx = app.active_stream_ranked_index();

    div()
        .id("cinema-sources-popover")
        .absolute()
        .right(t.s(24.0))
        .bottom(t.s(92.0))
        .w(t.s(400.0))
        .max_w(gpui::relative(0.92))
        .max_h(t.s(500.0))
        .rounded(px(16.0))
        .bg(rgba(0x111319eb))
        .border_1()
        .border_color(rgba(0xffffff1a))
        .shadow(t.modal_shadow())
        .overflow_hidden()
        .flex()
        .flex_col()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
            }),
        )
        .on_scroll(cx.listener(|_, _, _, cx| {
            cx.stop_propagation();
        }))
        // Header
        .child(
            div()
                .px(t.s(16.0))
                .py(t.s(12.0))
                .border_b_1()
                .border_color(rgba(0xffffff12))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(t.s(8.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(8.0))
                        .child(
                            div()
                                .text_size(t.s(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(0xf5f5f7))
                                .child("Kaynaklar"),
                        )
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .text_color(rgba(0xf5f5f778))
                                .child(format!("{total_sources}")),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(4.0))
                        .child(
                            div()
                                .id("cinema-sources-refresh-btn")
                                .px(t.s(9.0))
                                .py(px(4.5))
                                .rounded(px(7.0))
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgba(0xf5f5f7bf))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xffffff14)).text_color(rgb(0xffffff)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.refresh_streams_in_player(cx);
                                }))
                                .child(if app.streams_loading {
                                    "Yenileniyor..."
                                } else {
                                    "Yenile"
                                }),
                        )
                        .child(
                            cinema_icon_btn(
                                "cinema-sources-close",
                                t.s(28.0),
                                false,
                                icon_close(t.s(13.0), rgba(0xf5f5f7bf)),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_player_popovers(cx);
                            })),
                        ),
                ),
        )
                // Offline Active Source Indicator Strip (when playing from local offline downloads)
                .when(app.now_playing_offline_id.is_some(), |drawer| {
                    let mpv = &app.mpv_state;
                    let mut offline_specs: Vec<String> = Vec::new();
                    if let Some(res) = resolution_tag(mpv.width, mpv.height) {
                        offline_specs.push(res);
                    }
                    if let Some(vc) = friendly_video_codec(mpv.video_codec.as_deref()) {
                        if vc != "LIBMPV" {
                            offline_specs.push(vc);
                        }
                    }
                    if let Some(ac) = friendly_audio_codec(mpv.audio_codec.as_deref()) {
                        offline_specs.push(ac);
                    }
                    let offline_headline = if offline_specs.is_empty() {
                        "Yerel Çevrimdışı Dosya".to_string()
                    } else {
                        format!("Yerel Çevrimdışı Dosya · {}", offline_specs.join(" · "))
                    };

                    drawer.child(
                        div()
                            .px(t.s(16.0))
                            .py(t.s(9.0))
                            .bg(rgba(0xffffff08))
                            .border_b_1()
                            .border_color(rgba(0xffffff12))
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(t.s(8.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .w(px(5.0))
                                                    .h(px(5.0))
                                                    .rounded_full()
                                                    .bg(t.status_ok),
                                            )
                                            .child(
                                                div()
                                                    .text_size(t.s(10.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(rgba(0xf5f5f780))
                                                    .child("AKTİF KAYNAK"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(t.s(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(0xf5f5f7))
                                            .child("Çevrimdışı"),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(t.s(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgba(0xf5f5f7e6))
                                    .truncate()
                                    .child(offline_headline),
                            ),
                    )
                })
                // Active Stream Indicator Strip (hairline-separated, shows SpeedTier + dot)
                .when_some(
                    app.now_playing_stream
                        .as_ref()
                        .filter(|_| app.now_playing_offline_id.is_none()),
                    |drawer, active| {
                    let (active_headline, active_speed, active_tail) =
                        format_ranked_stream_row_parts(active);
                    let active_dot = speed_tier_dot_color(active.meta.speed_tier, t);
                    let active_fast = matches!(
                        active.meta.speed_tier,
                        SpeedTier::InstantHttp | SpeedTier::Jet
                    );
                    let active_summary = if active_tail.is_empty() {
                        active_headline
                    } else {
                        format!("{active_headline} · {active_tail}")
                    };

                    drawer.child(
                        div()
                            .px(t.s(16.0))
                            .py(t.s(9.0))
                            .bg(rgba(0xffffff08))
                            .border_b_1()
                            .border_color(rgba(0xffffff12))
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(t.s(8.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .w(px(5.0))
                                                    .h(px(5.0))
                                                    .rounded_full()
                                                    .bg(t.accent),
                                            )
                                            .child(
                                                div()
                                                    .text_size(t.s(10.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(rgba(0xf5f5f780))
                                                    .child("AKTİF KAYNAK"),
                                            ),
                                    )
                                    .when_some(active_speed, |hdr, tag| {
                                        hdr.child(
                                            div()
                                                .flex_shrink_0()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(5.0))
                                                .when_some(active_dot, |b, dot| {
                                                    b.child(
                                                        div()
                                                            .w(px(6.0))
                                                            .h(px(6.0))
                                                            .rounded_full()
                                                            .bg(dot)
                                                            .flex_shrink_0(),
                                                    )
                                                })
                                                .child(
                                                    div()
                                                        .text_size(t.s(11.0))
                                                        .font_weight(if active_fast {
                                                            FontWeight::MEDIUM
                                                        } else {
                                                            FontWeight::NORMAL
                                                        })
                                                        .text_color(if active_fast {
                                                            rgb(0xf5f5f7)
                                                        } else {
                                                            rgba(0xf5f5f7a6)
                                                        })
                                                        .child(tag),
                                                ),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(t.s(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgba(0xf5f5f7e6))
                                    .truncate()
                                    .child(active_summary),
                            ),
                    )
                })
                // Scrollable top-30 ranked streams list (flat hairline rows, ZERO row borders)
                .child(
                    div()
                        .id("cinema-sources-list")
                        .w_full()
                        .max_h(t.s(392.0))
                        .overflow_y_scroll()
                        .track_scroll(&app.player_sources_scroll)
                        .flex()
                        .flex_col()
                        .when(total_sources == 0, |el| {
                            el.child(
                                div()
                                    .px(t.s(16.0))
                                    .py(t.s(18.0))
                                    .text_size(t.s(12.0))
                                    .text_color(rgba(0xf5f5f780))
                                    .child(if app.now_playing_offline_id.is_some() {
                                        "Yerel Çevrimdışı Dosya üzerinden oynatılıyor."
                                    } else if app.streams_loading {
                                        "Kaynaklar taranıyor..."
                                    } else {
                                        "Bu içerik için listelenen kaynak bulunamadı."
                                    }),
                            )
                        })
                        .children(app.stream_rank.ranked.iter().take(30).enumerate().map(
                            |(idx, ranked)| {
                                let is_active = active_idx == Some(idx);
                                let is_tried = app.is_stream_blacklisted(&ranked.stream);
                                let is_last = idx + 1 == shown_count;
                                let (headline, speed_tag, tail_meta) =
                                    format_ranked_stream_row_parts(ranked);
                                let dot_color = speed_tier_dot_color(ranked.meta.speed_tier, t);
                                let is_fast = matches!(
                                    ranked.meta.speed_tier,
                                    SpeedTier::InstantHttp | SpeedTier::Jet
                                );
                                let has_speed = speed_tag.is_some();

                                div()
                                    .id(SharedString::from(format!("cinema-source-row-{idx}")))
                                    .relative()
                                    .px(t.s(16.0))
                                    .py(t.s(10.0))
                                    .bg(if is_active {
                                        rgba(0xffffff0e)
                                    } else {
                                        rgba(0x00000000)
                                    })
                                    .when(!is_last, |row| {
                                        row.border_b_1().border_color(rgba(0xffffff0d))
                                    })
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(t.s(10.0))
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.bg(if is_active {
                                            rgba(0xffffff16)
                                        } else {
                                            rgba(0xffffff10)
                                        })
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.switch_player_stream_index(idx, cx);
                                    }))
                                    // Crisp 2px left accent bar for active stream
                                    .when(is_active, |row| {
                                        row.child(
                                            div()
                                                .absolute()
                                                .left_0()
                                                .top(px(6.0))
                                                .bottom(px(6.0))
                                                .w(px(2.0))
                                                .rounded_full()
                                                .bg(t.accent),
                                        )
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.5))
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(t.s(6.0))
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_size(t.s(13.0))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(if is_active {
                                                                rgb(0xffffff)
                                                            } else if is_tried {
                                                                rgba(0xf5f5f780)
                                                            } else {
                                                                rgb(0xf5f5f7)
                                                            })
                                                            .child(headline),
                                                    )
                                                    .when(is_tried, |el| {
                                                        el.child(
                                                            div()
                                                                .flex_shrink_0()
                                                                .px(t.s(6.0))
                                                                .py(px(1.5))
                                                                .rounded(px(4.0))
                                                                .bg(rgba(0xffffff0a))
                                                                .text_size(t.s(9.5))
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(rgba(0xf5f5f76e))
                                                                .child("Denendi"),
                                                        )
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .w_full()
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(5.0))
                                                    .when_some(speed_tag, |sub, tag| {
                                                        sub.when_some(dot_color, |b, dot| {
                                                            b.child(
                                                                div()
                                                                    .w(px(6.0))
                                                                    .h(px(6.0))
                                                                    .rounded_full()
                                                                    .bg(dot)
                                                                    .flex_shrink_0(),
                                                            )
                                                        })
                                                        .child(
                                                            div()
                                                                .flex_shrink_0()
                                                                .text_size(t.s(11.5))
                                                                .font_weight(if is_fast {
                                                                    FontWeight::MEDIUM
                                                                } else {
                                                                    FontWeight::NORMAL
                                                                })
                                                                .text_color(if is_fast || is_active {
                                                                    rgba(0xf5f5f7d4)
                                                                } else {
                                                                    rgba(0xf5f5f78c)
                                                                })
                                                                .child(tag),
                                                        )
                                                    })
                                                    .when(has_speed && !tail_meta.is_empty(), |sub| {
                                                        sub.child(
                                                            div()
                                                                .flex_shrink_0()
                                                                .text_size(t.s(11.5))
                                                                .text_color(rgba(0xf5f5f75c))
                                                                .child("·"),
                                                        )
                                                    })
                                                    .when(!tail_meta.is_empty(), |sub| {
                                                        sub.child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .text_size(t.s(11.5))
                                                                .text_color(rgba(0xf5f5f78c))
                                                                .truncate()
                                                                .child(tail_meta),
                                                        )
                                                    }),
                                            ),
                                    )
                                    .when(is_active, |row| {
                                        row.child(icon_check(t.s(14.0), rgb(0xffffff)))
                                    })
                            },
                        )),
                )
        .into_any_element()
}

/// 2-column keyboard shortcut rows displayed inside the `?` cheat-sheet overlay,
/// accurately reflecting the bindings in `src/app.rs` (`S` = Altyazı Stüdyosu,
/// `G / H` = Altyazı gecikmesi, `Shift + G` = GPU Shader, `Shift + D` = Gece modu ses,
/// `B / Shift+B` = Sahne İşaretleri, `Ctrl+Shift+I` = Akış Bilgisi, Hold = 2× Hızlı İleri,
/// `F12 / Ctrl+Shift+S` = Ekran görüntüsü, `PgUp / PgDn` = Önceki / sonraki sahne).
const CINEMA_SHORTCUT_ROWS: &[((&str, &str), (&str, &str))] = &[
    (("Space", "Oynat / Duraklat"), ("← / →", "±10 saniye")),
    (
        ("Basılı Tut (Fare / Space)", "2× Hızlı İleri"),
        ("Shift + ← / →", "±30 saniye"),
    ),
    (
        ("0 – 9", "%0 – %90 konuma atla"),
        ("R", "Ne Dedi? (-10 sn + Altyazı)"),
    ),
    (
        ("B / Shift+B", "Sahne İşareti Ekle / Sonraki"),
        ("Shift+N / Shift+P", "Sonraki / Önceki Bölüm"),
    ),
    (("PgUp / PgDn", "Önceki / sonraki sahne"), ("P", "Mini Oynatıcı (PiP)")),
    (("↑ / ↓ / Tekerlek", "Ses düzeyi"), ("M", "Sesi kapat / aç")),
    (("A", "Ses kanalını değiştir"), ("Shift + D", "Gece modu ses")),
    (("S", "Altyazı Stüdyosu"), ("V", "Altyazıyı gizle / göster")),
    (("G / H", "Altyazı gecikmesi"), ("Shift + G", "GPU Shader profili")),
    (
        ("[ / ] / Backspace", "Hız (±0.25x / 1x)"),
        ("Z", "En-Boy / Yakınlaştırma (5 mod)"),
    ),
    (("E", "Bölümler listesi"), ("Q", "Kaynak değiştirici")),
    (("F12 / Ctrl+Shift+S", "Ekran görüntüsü"), ("Shift + F12", "Altyazılı görüntü")),
    (("X", "X-Ray bilgi paneli"), ("Ctrl+Shift+I", "Akış Bilgisi")),
    (("F", "Tam ekran"), ("T", "Her zaman üstte")),
    (("?", "Kısayolları aç / kapat"), ("Esc", "Paneli / oynatıcıyı kapat")),
    (("Çift Tık", "Tam ekran"), ("Sürükle-Bırak", "Yerel altyazı (.srt / .vtt)")),
];

/// Compact centered frosted keyboard shortcuts overlay (`w: 556px`, `app.player_shortcuts_open`).
/// Flat 2-column typographic table with horizontal hairlines and minimal borderless keycaps.
fn render_shortcuts_overlay(t: &ThemeTokens, cx: &mut Context<AetherApp>) -> AnyElement {
    let total_rows = CINEMA_SHORTCUT_ROWS.len();

    let render_cell = |keycap: &'static str, action: &'static str| -> AnyElement {
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(t.s(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(t.s(11.5))
                    .text_color(rgba(0xf5f5f7cc))
                    .child(action),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .px(t.s(7.0))
                    .py(px(2.5))
                    .rounded(px(5.0))
                    .bg(rgba(0xffffff14))
                    .text_size(t.s(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(0xf5f5f7))
                    .child(keycap),
            )
            .into_any_element()
    };

    div()
        .absolute()
        .inset_0()
        .pb(t.s(36.0))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .id("cinema-shortcuts-overlay")
                .w(t.s(556.0))
                .max_w(gpui::relative(0.92))
                .rounded(px(16.0))
                .bg(rgba(0x111319eb))
                .border_1()
                .border_color(rgba(0xffffff1a))
                .shadow(t.modal_shadow())
                .overflow_hidden()
                .flex()
                .flex_col()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }),
                )
                .on_scroll(cx.listener(|_, _, _, cx| {
                    cx.stop_propagation();
                }))
                // Header
                .child(
                    div()
                        .px(t.s(18.0))
                        .py(t.s(12.0))
                        .border_b_1()
                        .border_color(rgba(0xffffff12))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(t.s(10.0))
                        .child(
                            div()
                                .text_size(t.s(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(0xf5f5f7))
                                .child("Klavye Kısayolları"),
                        )
                        .child(
                            cinema_icon_btn(
                                "cinema-shortcuts-close",
                                t.s(28.0),
                                false,
                                icon_close(t.s(13.0), rgba(0xf5f5f7bf)),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_player_popovers(cx);
                            })),
                        ),
                )
                // Flat 2-column typographic table with horizontal hairlines (ZERO row borders)
                .child(
                    div()
                        .id("cinema-shortcuts-body")
                        .max_h(t.s(540.0))
                        .overflow_y_scroll()
                        .px(t.s(18.0))
                        .py(t.s(6.0))
                        .flex()
                        .flex_col()
                        .children(CINEMA_SHORTCUT_ROWS.iter().enumerate().map(
                            |(idx, &((lk, la), (rk, ra)))| {
                                let is_last = idx + 1 == total_rows;
                                div()
                                    .w_full()
                                    .py(t.s(7.5))
                                    .when(!is_last, |row| {
                                        row.border_b_1().border_color(rgba(0xffffff0d))
                                    })
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(t.s(20.0))
                                    .child(render_cell(lk, la))
                                    .child(render_cell(rk, ra))
                            },
                        )),
                ),
        )
        .into_any_element()
}

fn telemetry_row(label: &'static str, value: String, t: &ThemeTokens) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(t.s(8.0))
        .child(
            div()
                .text_size(t.s(11.0))
                .text_color(rgba(0xf5f5f780))
                .child(label),
        )
        .child(
            div()
                .text_size(t.s(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(0xf5f5f7))
                .truncate()
                .child(value),
        )
        .into_any_element()
}

/// Floating 3-Tab `Altyazı Stüdyosu` Drawer (`w: 540px`, `right: 24px, bottom: 92px`, key `S`).
/// ONE outer glass container, active source + 1-click recovery strip, inline instant sync bar,
/// borderless text tabs with 2px white underline, and flat borderless rows (up to 12 TR + 6 EN).
fn render_subtitle_popover(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let active_badge = active_subtitle_badge_label(app);
    let tabs = [
        (SubStudioTab::Subtitles, "Altyazılar"),
        (SubStudioTab::Sync, "Senkron"),
        (SubStudioTab::Appearance, "Görünüm"),
    ];

    div()
        .id("cinema-subtitle-popover")
        .absolute()
        .right(t.s(24.0))
        .bottom(t.s(92.0))
        .w(t.s(544.0))
        .max_w(gpui::relative(0.92))
        .max_h(gpui::relative(0.80))
        .rounded(px(16.0))
        .bg(rgba(0x111319ee))
        .border_1()
        .border_color(rgba(0xffffff1a))
        .shadow(t.modal_shadow())
        .overflow_hidden()
        .occlude()
        .flex()
        .flex_col()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
            }),
        )
        .on_scroll(cx.listener(|_, _, _, cx| {
            cx.stop_propagation();
        }))
        // Header: Title + Active Source Badge + Status + Close
        .child(
            div()
                .px(t.s(16.0))
                .pt(t.s(13.0))
                .pb(t.s(8.0))
                .flex()
                .flex_row()
                .items_start()
                .justify_between()
                .gap(t.s(10.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap(t.s(8.0))
                                .child(
                                    div()
                                        .text_size(t.s(14.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(0xf5f5f7))
                                        .child("Altyazı Stüdyosu"),
                                )
                                .when_some(active_badge, |row, badge| {
                                    row.child(
                                        div()
                                            .px(t.s(8.5))
                                            .py(px(2.5))
                                            .rounded_full()
                                            .bg(rgba(0xffffff14))
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(5.5))
                                            .max_w(t.s(290.0))
                                            .child(
                                                div()
                                                    .w(px(5.5))
                                                    .h(px(5.5))
                                                    .rounded_full()
                                                    .bg(if app.sub_translating {
                                                        t.accent
                                                    } else {
                                                        t.status_ok
                                                    })
                                                    .flex_shrink_0(),
                                            )
                                            .child(
                                                div()
                                                    .text_size(t.s(10.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(rgb(0xf5f5f7))
                                                    .truncate()
                                                    .child(badge),
                                            ),
                                    )
                                }),
                        )
                        .when_some(app.sub_status_msg.as_ref(), |el, msg| {
                            el.child(
                                div()
                                    .text_size(t.s(11.0))
                                    .text_color(rgba(0xf5f5f78c))
                                    .truncate()
                                    .child(msg.clone()),
                            )
                        }),
                )
                .child(
                    cinema_icon_btn(
                        "cinema-sub-close",
                        t.s(28.0),
                        false,
                        icon_close(t.s(13.0), rgba(0xf5f5f7bf)),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sub_studio_open = false;
                        cx.notify();
                    })),
                ),
        )
        // Borderless text tabs with crisp 2px white bottom bar (zero pill wrapper)
        .child(
            div()
                .px(t.s(16.0))
                .border_b_1()
                .border_color(rgba(0xffffff12))
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(18.0))
                .children(tabs.into_iter().map(|(tab, label)| {
                    let active = app.sub_studio_tab == tab;
                    div()
                        .id(SharedString::from(format!("cinema-sub-tab-{label}")))
                        .pt(t.s(2.0))
                        .pb(t.s(8.0))
                        .relative()
                        .text_size(t.s(12.0))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if active {
                            rgb(0xffffff)
                        } else {
                            rgba(0xf5f5f778)
                        })
                        .cursor_pointer()
                        .hover(|s| s.text_color(rgb(0xf5f5f7)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.sub_studio_tab = tab;
                            cx.notify();
                        }))
                        .child(label)
                        .when(active, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .right_0()
                                    .bottom_0()
                                    .h(px(2.0))
                                    .rounded_full()
                                    .bg(rgb(0xffffff)),
                            )
                        })
                })),
        )
        // Tab Body
        .child(match app.sub_studio_tab {
            SubStudioTab::Subtitles => render_cinema_sub_tab_tracks(app, t, cx),
            SubStudioTab::Sync => render_cinema_sub_tab_sync(app, t, cx),
            SubStudioTab::Appearance => render_cinema_sub_tab_appearance(app, t, cx),
        })
        .into_any_element()
}

fn render_cinema_sub_tab_tracks(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let sub_tracks = app.mpv_state.subtitle_tracks();
    let visible_candidates = select_visible_subtitle_candidates(&app.sub_candidates);
    let visible_count = visible_candidates.len();
    let total_candidates = app.sub_candidates.len();
    let has_tr_sub = app.has_turkish_subtitle();
    let ai_ready = app.ai_ready_for_auto();
    let engine_summary = app.ai_active_engine_summary_tr();
    let show_error_bar =
        !app.sub_translating && (app.ai_sub_needs_setup || app.ai_sub_error.is_some());
    let sub_delay = app.mpv_state.sub_delay;
    let delay_nonzero = sub_delay.is_finite() && sub_delay.abs() >= 0.005;
    let delay_reset_label = format_sub_delay_inline_label(sub_delay);
    let can_export = can_export_active_subtitle(app);
    let is_manual_local = is_active_subtitle_manual_local(app);
    let manual_is_en = is_manual_local && app.active_sub_lang.as_deref() == Some("en");

    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        // 1. 1-Click Self-Healing Recovery Strip (ALWAYS visible)
        .child(
            div()
                .px(t.s(14.0))
                .py(t.s(10.0))
                .bg(rgba(0xffffff07))
                .border_b_1()
                .border_color(rgba(0xffffff10))
                .flex()
                .flex_col()
                .gap(t.s(7.5))
                // Quiet status hint when TR subtitle is missing or showing AI readiness
                .when(!has_tr_sub && !app.sub_translating, |col| {
                    col.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(t.s(6.0))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .w(px(5.5))
                                    .h(px(5.5))
                                    .rounded_full()
                                    .bg(if ai_ready { t.status_ok } else { t.status_warn }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(t.s(11.0))
                                    .text_color(rgba(0xf5f5f7bf))
                                    .child(format!(
                                        "Türkçe altyazı bulunamadı · AI Motoru: {engine_summary}"
                                    )),
                            ),
                    )
                })
                // 3 Instant Recovery Buttons + Clean Çift Dil Toggle
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(t.s(5.5))
                        // 1) Bozuk / Uyumsuz? Sonrakini Dene
                        .child(
                            div()
                                .id("cinema-sub-reject-next")
                                .px(t.s(10.5))
                                .py(t.s(5.5))
                                .rounded(px(8.0))
                                .bg(rgba(0xffffff14))
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(0xf5f5f7))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xffffff24)).text_color(rgb(0xffffff)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.reject_current_and_try_next_turkish(cx);
                                }))
                                .child("Bozuk / Uyumsuz? Sonrakini Dene"),
                        )
                        // 2) İnternetten Yeniden Ara
                        .child(
                            div()
                                .id("cinema-sub-force-rescan")
                                .px(t.s(10.5))
                                .py(t.s(5.5))
                                .rounded(px(8.0))
                                .bg(rgba(0xffffff10))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(5.0))
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgba(0xf5f5f7e6))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xffffff1f)).text_color(rgb(0xffffff)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.force_rescan_subtitles_from_internet(cx);
                                }))
                                .child(icon_refresh(t.s(11.5), rgba(0xf5f5f7cc)))
                                .child(if app.sub_loading {
                                    "Aranıyor..."
                                } else {
                                    "İnternetten Yeniden Ara"
                                }),
                        )
                        // 3) Always-visible En İyi İngilizceyi AI ile Çevir
                        .child(
                            div()
                                .id("cinema-sub-translate-best-en")
                                .px(t.s(11.0))
                                .py(t.s(5.5))
                                .rounded(px(8.0))
                                .bg(if !has_tr_sub && !app.sub_translating {
                                    rgb(0xf5f5f7).into()
                                } else {
                                    rgba(0xffffff14)
                                })
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if !has_tr_sub && !app.sub_translating {
                                    rgb(0x09090c)
                                } else {
                                    rgb(0xf5f5f7)
                                })
                                .cursor_pointer()
                                .hover(move |s| {
                                    if !has_tr_sub && !app.sub_translating {
                                        s.bg(rgb(0xffffff))
                                    } else {
                                        s.bg(rgba(0xffffff26)).text_color(rgb(0xffffff))
                                    }
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.translate_best_english_with_ai(cx);
                                }))
                                .child(if app.sub_translating {
                                    "AI Çevriliyor..."
                                } else {
                                    "En İyi İngilizceyi AI ile Çevir"
                                }),
                        )
                        // Clean Çift Dil Toggle
                        .child(
                            div()
                                .id("cinema-sub-dual-toggle")
                                .px(t.s(10.0))
                                .py(t.s(5.5))
                                .rounded(px(8.0))
                                .bg(if app.config.dual_sub {
                                    rgba(0xffffff22)
                                } else {
                                    rgba(0xffffff0c)
                                })
                                .text_size(t.s(11.0))
                                .font_weight(if app.config.dual_sub {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if app.config.dual_sub {
                                    rgb(0xffffff)
                                } else {
                                    rgba(0xf5f5f7cc)
                                })
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xffffff1f)).text_color(rgb(0xffffff)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_dual_subtitle(cx);
                                }))
                                .child(if app.config.dual_sub {
                                    "Çift Dil: TR+EN"
                                } else {
                                    "Çift Dil"
                                }),
                        )
                        // Manual Subtitle Import (.srt/.ass/.vtt/.sub/.zip)
                        .child(
                            div()
                                .id("cinema-sub-import-local")
                                .px(t.s(10.5))
                                .py(t.s(5.5))
                                .rounded(px(8.0))
                                .bg(rgba(0xffffff12))
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgba(0xf5f5f7e6))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xffffff22)).text_color(rgb(0xffffff)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_manual_subtitle_picker(cx);
                                }))
                                .child("Dosyadan Yükle (.srt/.ass)"),
                        )
                        // Export Active Subtitle (.srt)
                        .when(can_export, |row| {
                            row.child(
                                div()
                                    .id("cinema-sub-export-srt")
                                    .px(t.s(10.0))
                                    .py(t.s(5.5))
                                    .rounded(px(8.0))
                                    .bg(rgba(0xffffff10))
                                    .text_size(t.s(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgba(0xf5f5f7dc))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgba(0xffffff20)).text_color(rgb(0xffffff)))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.export_active_subtitle_as_srt(cx);
                                    }))
                                    .child("Dışa Aktar (.srt)"),
                            )
                        })
                        // 1-Click AI Translate for Manual EN Local Subtitle
                        .when(manual_is_en, |row| {
                            row.child(
                                div()
                                    .id("cinema-sub-translate-manual-en")
                                    .px(t.s(10.5))
                                    .py(t.s(5.5))
                                    .rounded(px(8.0))
                                    .bg(rgb(0xf5f5f7))
                                    .text_size(t.s(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(0x09090c))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgb(0xffffff)))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.translate_active_manual_subtitle_with_ai(cx);
                                    }))
                                    .child(if app.sub_translating {
                                        "AI Çevriliyor..."
                                    } else {
                                        "Bu Dosyayı AI ile Çevir"
                                    }),
                            )
                        })
                        // Remove Local Manual Subtitle Preference
                        .when(is_manual_local, |row| {
                            row.child(
                                div()
                                    .id("cinema-sub-clear-manual")
                                    .px(t.s(10.0))
                                    .py(t.s(5.5))
                                    .rounded(px(8.0))
                                    .bg(rgba(0xef444424))
                                    .text_size(t.s(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgba(0xfca5a5ff))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgba(0xef444438)).text_color(rgb(0xffffff)))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.clear_manual_subtitle_pref(cx);
                                    }))
                                    .child("Yerel Altyazıyı Kaldır"),
                            )
                        }),
                ),
        )
        // 2. Inline Instant Sync Bar: -0.5s | -0.1s | Sıfırla (0.0s) | +0.1s | +0.5s
        .child(
            div()
                .id("cinema-sub-inline-sync-bar")
                .px(t.s(14.0))
                .py(t.s(7.5))
                .border_b_1()
                .border_color(rgba(0xffffff0f))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(t.s(8.0))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(t.s(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgba(0xf5f5f78c))
                        .child("Anlık Senkron"),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(4.0))
                        .child(
                            div()
                                .id("cinema-inline-sync-m05")
                                .px(t.s(8.0))
                                .py(t.s(4.0))
                                .rounded(px(6.0))
                                .bg(rgba(0xffffff10))
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgba(0xf5f5f7dc))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xffffff20)).text_color(rgb(0xffffff)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mpv_adjust_sub_delay(-0.5, cx);
                                }))
                                .child("-0.5s"),
                        )
                        .child(
                            div()
                                .id("cinema-inline-sync-m01")
                                .px(t.s(8.0))
                                .py(t.s(4.0))
                                .rounded(px(6.0))
                                .bg(rgba(0xffffff10))
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgba(0xf5f5f7dc))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xffffff20)).text_color(rgb(0xffffff)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mpv_adjust_sub_delay(-0.1, cx);
                                }))
                                .child("-0.1s"),
                        )
                        .child(
                            div()
                                .id("cinema-inline-sync-reset")
                                .px(t.s(9.5))
                                .py(t.s(4.0))
                                .rounded(px(6.0))
                                .bg(if delay_nonzero {
                                    rgba(0xffffff22)
                                } else {
                                    rgba(0xffffff0d)
                                })
                                .text_size(t.s(11.0))
                                .font_weight(if delay_nonzero {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if delay_nonzero {
                                    rgb(0xffffff)
                                } else {
                                    rgba(0xf5f5f7bf)
                                })
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xffffff2b)).text_color(rgb(0xffffff)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mpv_reset_sub_delay(cx);
                                }))
                                .child(delay_reset_label),
                        )
                        .child(
                            div()
                                .id("cinema-inline-sync-p01")
                                .px(t.s(8.0))
                                .py(t.s(4.0))
                                .rounded(px(6.0))
                                .bg(rgba(0xffffff10))
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgba(0xf5f5f7dc))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xffffff20)).text_color(rgb(0xffffff)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mpv_adjust_sub_delay(0.1, cx);
                                }))
                                .child("+0.1s"),
                        )
                        .child(
                            div()
                                .id("cinema-inline-sync-p05")
                                .px(t.s(8.0))
                                .py(t.s(4.0))
                                .rounded(px(6.0))
                                .bg(rgba(0xffffff10))
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgba(0xf5f5f7dc))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xffffff20)).text_color(rgb(0xffffff)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mpv_adjust_sub_delay(0.5, cx);
                                }))
                                .child("+0.5s"),
                        ),
                ),
        )
        // 3. Flat Live AI Progress Strip while translating
        .when(app.sub_translating, |el| {
            let (pct, done, total, model_lbl) = if let Some(ref p) = app.ai_sub_progress {
                (p.percent, p.translated_cues, p.total_cues, p.model.clone())
            } else {
                (0u8, 0usize, 0usize, app.ai_active_engine_summary_tr())
            };
            let headline = if total > 0 {
                format!("AI Çeviri · %{pct} · {done}/{total} satır")
            } else {
                "AI Çeviri hazırlanıyor...".to_string()
            };
            let fill_ratio = if total > 0 {
                (pct as f32 / 100.0).clamp(0.04, 1.0)
            } else {
                0.08
            };

            el.child(
                div()
                    .id("cinema-ai-progress-card")
                    .px(t.s(16.0))
                    .py(t.s(10.0))
                    .bg(rgba(0xffffff0a))
                    .border_b_1()
                    .border_color(rgba(0xffffff0f))
                    .flex()
                    .flex_col()
                    .gap(t.s(6.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(t.s(8.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(t.s(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(0xf5f5f7))
                                    .child(headline),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(t.s(8.0))
                                    .child(
                                        div()
                                            .text_size(t.s(10.5))
                                            .text_color(rgba(0xf5f5f788))
                                            .child(model_lbl),
                                    )
                                    .child(
                                        div()
                                            .id("cinema-ai-cancel-btn")
                                            .px(t.s(9.0))
                                            .py(px(3.5))
                                            .rounded(px(6.0))
                                            .bg(rgba(0xffffff14))
                                            .text_size(t.s(10.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(0xf5f5f7))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(rgba(0xffffff26)))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cancel_ai_subtitle_translation(cx);
                                            }))
                                            .child("İptal"),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(3.0))
                            .rounded_full()
                            .bg(rgba(0xffffff1f))
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(fill_ratio))
                                    .rounded_full()
                                    .bg(t.accent),
                            ),
                    ),
            )
        })
        // 4. Flat Zero-Config Setup / Error Strip
        .when(show_error_bar, |el| {
            let err_text = app.ai_sub_error.clone().unwrap_or_else(|| {
                "AI motoru yapılandırılmadı. Ayarlar'dan Ücretsiz Bulut'u seçin veya Ücretsiz Yerel AI'ı tek tıkla kurun."
                    .to_string()
            });
            let needs_setup = app.ai_sub_needs_setup;

            el.child(
                div()
                    .id("cinema-ai-setup-bar")
                    .px(t.s(16.0))
                    .py(t.s(9.5))
                    .bg(rgba(0xffffff0a))
                    .border_b_1()
                    .border_color(rgba(0xffffff0f))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(t.s(10.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(t.s(11.0))
                            .text_color(rgb(0xf5f5f7))
                            .child(err_text),
                    )
                    .when(needs_setup, |row| {
                        row.child(
                            div()
                                .id("cinema-ai-open-settings")
                                .flex_shrink_0()
                                .px(t.s(12.0))
                                .py(t.s(5.0))
                                .rounded_full()
                                .bg(rgb(0xf5f5f7))
                                .text_color(rgb(0x09090c))
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(0xffffff)))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_ai_settings_from_player(window, cx);
                                }))
                                .child("AI Ayarlarını Aç"),
                        )
                    }),
            )
        })
        // 5. Scrollable Flat Borderless Lists (Up to 12 TR + 6 EN Online Matches + Embedded MPV Tracks)
        .child(
            div()
                .id("cinema-sub-candidates")
                .max_h(t.s(308.0))
                .overflow_y_scroll()
                .px(t.s(8.0))
                .py(t.s(8.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                // Section 1: Online Candidates
                .child(
                    div()
                        .px(t.s(10.0))
                        .py(t.s(4.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(t.s(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgba(0xf5f5f770))
                                .child(if total_candidates > visible_count {
                                    format!(
                                        "ÇEVRİMİÇİ EŞLEŞMELER ({visible_count} / {total_candidates})"
                                    )
                                } else {
                                    format!("ÇEVRİMİÇİ EŞLEŞMELER ({visible_count})")
                                }),
                        )
                        .child(
                            div()
                                .text_size(t.s(10.0))
                                .text_color(rgba(0xf5f5f759))
                                .child("En fazla 12 TR + 6 EN"),
                        ),
                )
                .when(visible_candidates.is_empty(), |el| {
                    el.child(
                        div()
                            .px(t.s(10.0))
                            .py(t.s(10.0))
                            .text_size(t.s(11.5))
                            .text_color(rgba(0xf5f5f780))
                            .child(if app.sub_loading {
                                "Çevrimiçi altyazı kaynakları taranıyor..."
                            } else {
                                "Çevrimiçi altyazı bulunamadı. 'İnternetten Yeniden Ara' ile tüm sağlayıcıları tekrar sorgulayabilirsiniz."
                            }),
                    )
                })
                .children(visible_candidates.into_iter().map(|(idx, cand)| {
                    let active = app.sub_active_index == Some(idx)
                        || app.sub_active_online_url.as_deref() == Some(cand.url.as_str());
                    let is_rejected = app.sub_blacklisted_urls.contains(&cand.url);
                    let is_en = cand.lang_code.eq_ignore_ascii_case("en")
                        || cand.lang_code.eq_ignore_ascii_case("eng");
                    let cand_for_ai = cand.clone();
                    let label = cand
                        .movie_release_name
                        .clone()
                        .or_else(|| cand.subtitle_file_name.clone())
                        .unwrap_or_else(|| cand.label.clone());
                    let fps_badge = cand.fps_label();
                    let is_hi = cand.hearing_impaired || cand.is_sdh;
                    let is_forced = cand.is_forced;
                    let source_name = if cand.source.trim().is_empty() {
                        "Eklenti".to_string()
                    } else {
                        cand.source.trim().to_string()
                    };

                    div()
                        .id(SharedString::from(format!("cinema-sub-cand-{idx}")))
                        .px(t.s(10.0))
                        .py(t.s(7.0))
                        .rounded(px(8.0))
                        .bg(if active {
                            rgba(0xffffff16)
                        } else {
                            rgba(0x00000000)
                        })
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(t.s(8.0))
                        .cursor_pointer()
                        .hover(move |s| {
                            s.bg(if active {
                                rgba(0xffffff1d)
                            } else {
                                rgba(0xffffff12)
                            })
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.load_subtitle_candidate(idx, cx);
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.5))
                                // Line 1: Lang pill + Release name
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(t.s(6.0))
                                        .min_w_0()
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .px(px(5.0))
                                                .py(px(1.0))
                                                .rounded(px(4.0))
                                                .bg(if is_rejected {
                                                    rgba(0xffffff0a)
                                                } else if is_en {
                                                    rgba(0xffffff12)
                                                } else {
                                                    rgba(0xffffff1c)
                                                })
                                                .text_size(t.s(9.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(if is_rejected {
                                                    rgba(0xf5f5f76e)
                                                } else {
                                                    rgb(0xf5f5f7)
                                                })
                                                .child(cand.lang_code.to_uppercase()),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(t.s(11.5))
                                                .font_weight(if active {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::NORMAL
                                                })
                                                .text_color(if active {
                                                    rgb(0xffffff)
                                                } else if is_rejected {
                                                    rgba(0xf5f5f770)
                                                } else {
                                                    rgba(0xf5f5f7e6)
                                                })
                                                .child(label),
                                        ),
                                )
                                // Line 2: Provider source + FPS badge + HI / Forced + Reddedildi
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .flex_wrap()
                                        .items_center()
                                        .gap(t.s(5.0))
                                        .child(
                                            div()
                                                .text_size(t.s(10.0))
                                                .text_color(if is_rejected {
                                                    rgba(0xf5f5f759)
                                                } else {
                                                    rgba(0xf5f5f780)
                                                })
                                                .child(source_name),
                                        )
                                        .when_some(fps_badge, |meta_row, fps| {
                                            meta_row.child(
                                                div()
                                                    .px(px(5.0))
                                                    .py(px(1.0))
                                                    .rounded(px(4.0))
                                                    .bg(rgba(0xffffff0d))
                                                    .text_size(t.s(9.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(rgba(0xf5f5f7a6))
                                                    .child(fps),
                                            )
                                        })
                                        .when(is_hi, |meta_row| {
                                            meta_row.child(
                                                div()
                                                    .px(px(5.0))
                                                    .py(px(1.0))
                                                    .rounded(px(4.0))
                                                    .bg(rgba(0xffffff0d))
                                                    .text_size(t.s(9.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(rgba(0xf5f5f799))
                                                    .child("HI"),
                                            )
                                        })
                                        .when(is_forced, |meta_row| {
                                            meta_row.child(
                                                div()
                                                    .px(px(5.0))
                                                    .py(px(1.0))
                                                    .rounded(px(4.0))
                                                    .bg(rgba(0xffffff0d))
                                                    .text_size(t.s(9.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(rgba(0xf5f5f799))
                                                    .child("Forced"),
                                            )
                                        })
                                        .when(is_rejected, |meta_row| {
                                            meta_row.child(
                                                div()
                                                    .px(px(5.5))
                                                    .py(px(1.0))
                                                    .rounded(px(4.0))
                                                    .bg(rgba(0xffffff0a))
                                                    .text_size(t.s(9.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(rgba(0xf5f5f770))
                                                    .child("Reddedildi"),
                                            )
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(7.0))
                                .when(is_en, |row| {
                                    row.child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "cinema-sub-cand-ai-{idx}"
                                            )))
                                            .px(t.s(8.0))
                                            .py(px(2.5))
                                            .rounded_full()
                                            .bg(rgba(0xffffff14))
                                            .text_size(t.s(10.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgba(0xf5f5f7e6))
                                            .cursor_pointer()
                                            .hover(|s| {
                                                s.bg(rgb(0xf5f5f7)).text_color(rgb(0x09090c))
                                            })
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|_, _, _, cx| {
                                                    cx.stop_propagation();
                                                }),
                                            )
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.start_ai_translate_source(
                                                    AiSubSource::Online {
                                                        index: idx,
                                                        candidate: cand_for_ai.clone(),
                                                    },
                                                    false,
                                                    cx,
                                                );
                                            }))
                                            .child("AI -> TR"),
                                    )
                                })
                                .child(
                                    div()
                                        .text_size(t.s(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(if is_rejected {
                                            rgba(0xf5f5f759)
                                        } else if cand.match_score >= 85 {
                                            t.status_ok
                                        } else {
                                            rgba(0xf5f5f788)
                                        })
                                        .child(format!("{}%", cand.match_score)),
                                )
                                .when(active, |row| {
                                    row.child(icon_check(t.s(13.0), rgb(0xffffff)))
                                }),
                        )
                }))
                // Hairline divider before MPV Tracks
                .child(div().my(t.s(6.0)).mx(t.s(10.0)).h(px(1.0)).bg(rgba(0xffffff0f)))
                // Section 2: Embedded MPV Tracks
                .child(
                    div()
                        .px(t.s(10.0))
                        .py(t.s(4.0))
                        .text_size(t.s(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgba(0xf5f5f770))
                        .child(format!("MPV PARÇALARI ({})", sub_tracks.len())),
                )
                .child({
                    let is_off =
                        app.mpv_state.active_sid.is_none() && app.sub_active_index.is_none();
                    div()
                        .id("cinema-mpv-sub-off")
                        .px(t.s(10.0))
                        .py(t.s(7.0))
                        .rounded(px(8.0))
                        .bg(if is_off {
                            rgba(0xffffff16)
                        } else {
                            rgba(0x00000000)
                        })
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xffffff12)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.sub_active_index = None;
                            this.sub_active_online_url = None;
                            this.sub_active_source_label = None;
                            this.mpv_select_sub_track(None, cx);
                        }))
                        .child(
                            div()
                                .text_size(t.s(12.0))
                                .font_weight(if is_off {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if is_off {
                                    rgb(0xffffff)
                                } else {
                                    rgba(0xf5f5f7cc)
                                })
                                .child("Kapalı"),
                        )
                        .when(is_off, |row| {
                            row.child(icon_check(t.s(13.0), rgb(0xffffff)))
                        })
                })
                .children(sub_tracks.into_iter().take(10).map(|tr| {
                    let sid = tr.id;
                    let selected = app.mpv_state.active_sid == Some(sid);
                    let is_rejected = app.sub_blacklisted_sids.contains(&sid);
                    let is_forced = tr.forced;
                    let is_embedded = !tr.external;
                    let embedded_ai = app.embedded_english_sub_source(tr);
                    let tr_label = tr
                        .title
                        .clone()
                        .or_else(|| tr.lang.clone())
                        .unwrap_or_else(|| format!("Parça #{sid}"));

                    div()
                        .id(SharedString::from(format!("cinema-mpv-sub-{sid}")))
                        .px(t.s(10.0))
                        .py(t.s(7.0))
                        .rounded(px(8.0))
                        .bg(if selected {
                            rgba(0xffffff16)
                        } else {
                            rgba(0x00000000)
                        })
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(t.s(8.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xffffff12)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.mpv_select_sub_track(Some(sid), cx);
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(6.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(t.s(12.0))
                                        .font_weight(if selected {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(if selected {
                                            rgb(0xffffff)
                                        } else if is_rejected {
                                            rgba(0xf5f5f770)
                                        } else {
                                            rgba(0xf5f5f7dc)
                                        })
                                        .child(tr_label),
                                )
                                .when(is_embedded, |row| {
                                    row.child(
                                        div()
                                            .flex_shrink_0()
                                            .px(px(5.0))
                                            .py(px(1.0))
                                            .rounded(px(4.0))
                                            .bg(rgba(0xffffff0d))
                                            .text_size(t.s(9.5))
                                            .text_color(rgba(0xf5f5f78c))
                                            .child("MKV"),
                                    )
                                })
                                .when(is_forced, |row| {
                                    row.child(
                                        div()
                                            .flex_shrink_0()
                                            .px(px(5.0))
                                            .py(px(1.0))
                                            .rounded(px(4.0))
                                            .bg(rgba(0xffffff0d))
                                            .text_size(t.s(9.5))
                                            .text_color(rgba(0xf5f5f78c))
                                            .child("Forced"),
                                    )
                                })
                                .when(is_rejected, |row| {
                                    row.child(
                                        div()
                                            .flex_shrink_0()
                                            .px(px(5.5))
                                            .py(px(1.0))
                                            .rounded(px(4.0))
                                            .bg(rgba(0xffffff0a))
                                            .text_size(t.s(9.5))
                                            .text_color(rgba(0xf5f5f770))
                                            .child("Reddedildi"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(7.0))
                                .when_some(embedded_ai, |row, ai_src| {
                                    row.child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "cinema-mpv-sub-ai-{sid}"
                                            )))
                                            .px(t.s(8.0))
                                            .py(px(2.5))
                                            .rounded_full()
                                            .bg(rgba(0xffffff14))
                                            .text_size(t.s(10.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgba(0xf5f5f7e6))
                                            .cursor_pointer()
                                            .hover(|s| {
                                                s.bg(rgb(0xf5f5f7)).text_color(rgb(0x09090c))
                                            })
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|_, _, _, cx| {
                                                    cx.stop_propagation();
                                                }),
                                            )
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.start_ai_translate_source(
                                                    ai_src.clone(),
                                                    false,
                                                    cx,
                                                );
                                            }))
                                            .child("AI -> TR"),
                                    )
                                })
                                .when(selected, |row| {
                                    row.child(icon_check(t.s(13.0), rgb(0xffffff)))
                                }),
                        )
                })),
        )
        .into_any_element()
}

fn render_cinema_sub_tab_sync(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let sub_delay = app.mpv_state.sub_delay;
    let steps: [(&str, f64); 6] = [
        ("-2.0s", -2.0),
        ("-0.5s", -0.5),
        ("-0.25s", -0.25),
        ("+0.25s", 0.25),
        ("+0.5s", 0.5),
        ("+2.0s", 2.0),
    ];
    let nearby_cues = app.nearby_active_sub_cues();
    let point_a = app.sub_sync_point_a;
    let fps_hint = app.sub_fps_mismatch_hint;
    let duration_warn = app.sub_duration_warning.clone();
    let anchor_busy = app.sub_anchor_sync_busy;
    let anchor_result = app.sub_anchor_sync_result.clone();

    div()
        .id("cinema-sub-sync-scroll")
        .flex_1()
        .min_h_0()
        .max_h(t.s(420.0))
        .overflow_y_scroll()
        .px(t.s(16.0))
        .py(t.s(13.0))
        .flex()
        .flex_col()
        .gap(t.s(12.0))
        // 1. Auto-Alert Banners (FPS mismatch + duration warning)
        .when_some(fps_hint, |col, (from_fps, to_fps)| {
            col.child(
                div()
                    .id("cinema-sub-fps-alert-banner")
                    .px(t.s(11.0))
                    .py(t.s(8.5))
                    .rounded(px(9.0))
                    .bg(rgba(0xf59e0b1a))
                    .border_1()
                    .border_color(rgba(0xf59e0b42))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(t.s(10.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(t.s(7.0))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .w(px(6.0))
                                    .h(px(6.0))
                                    .rounded_full()
                                    .bg(rgba(0xf59e0bff)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(t.s(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgba(0xfde68aff))
                                    .child("FPS hız farkı tespit edildi"),
                            ),
                    )
                    .child(
                        div()
                            .id("cinema-sub-fps-hint-apply")
                            .flex_shrink_0()
                            .px(t.s(10.0))
                            .py(px(4.5))
                            .rounded(px(7.0))
                            .bg(rgba(0xf59e0bff))
                            .text_size(t.s(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(0x09090c))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgba(0xfbbf24ff)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.apply_sub_fps_convert(from_fps, to_fps, cx);
                            }))
                            .child(format!("{from_fps:.3} -> {to_fps:.3} Düzelt")),
                    ),
            )
        })
        .when_some(duration_warn, |col, warn| {
            col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(t.s(6.5))
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(px(5.0))
                            .h(px(5.0))
                            .rounded_full()
                            .bg(rgba(0xf59e0bcc)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(t.s(10.5))
                            .text_color(rgba(0xf5f5f78c))
                            .child(warn),
                    ),
            )
        })
        // 2. Fine Delay Offset Controls
        .child(
            div()
                .flex()
                .flex_col()
                .gap(t.s(8.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(t.s(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(0xf5f5f7))
                                        .child(format!("Altyazı Gecikmesi: {:+.2} sn", sub_delay)),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(10.5))
                                        .text_color(rgba(0xf5f5f778))
                                        .child("Kısayol: G (-0.25 sn) · H (+0.25 sn)"),
                                ),
                        )
                        .child(
                            div()
                                .id("cinema-sub-sync-reset")
                                .px(t.s(11.0))
                                .py(t.s(5.0))
                                .rounded_full()
                                .bg(rgb(0xf5f5f7))
                                .text_color(rgb(0x09090c))
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(0xffffff)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mpv_reset_sub_delay(cx);
                                }))
                                .child("0.0s Sıfırla"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap(t.s(5.5))
                        .children(steps.into_iter().map(|(lbl, delta)| {
                            div()
                                .id(SharedString::from(format!("cinema-sync-{lbl}")))
                                .px(t.s(10.5))
                                .py(t.s(5.5))
                                .rounded(px(7.5))
                                .bg(rgba(0xffffff12))
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(0xf5f5f7))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xffffff22)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.mpv_adjust_sub_delay(delta, cx);
                                }))
                                .child(lbl)
                        })),
                ),
        )
        .child(div().h(px(1.0)).w_full().bg(rgba(0xffffff10)))
        // 3. 1-Click FPS Drift Converter Row
        .child(
            div()
                .flex()
                .flex_col()
                .gap(t.s(7.0))
                .child(
                    div()
                        .text_size(t.s(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgba(0xf5f5f770))
                        .child("FPS KAYMA DÖNÜŞTÜRÜCÜ"),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(t.s(5.5))
                        .children(SUB_FPS_PRESETS.iter().enumerate().map(
                            |(idx, &(label, from_fps, to_fps))| {
                                div()
                                    .id(SharedString::from(format!("cinema-fps-preset-{idx}")))
                                    .px(t.s(9.5))
                                    .py(t.s(5.5))
                                    .rounded(px(7.5))
                                    .bg(rgba(0xffffff10))
                                    .text_size(t.s(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgba(0xf5f5f7e6))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgba(0xffffff22)).text_color(rgb(0xffffff)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.apply_sub_fps_convert(from_fps, to_fps, cx);
                                    }))
                                    .child(label)
                            },
                        ))
                        .child(
                            div()
                                .id("cinema-sub-sync-reset-all")
                                .px(t.s(10.0))
                                .py(t.s(5.5))
                                .rounded(px(7.5))
                                .bg(rgba(0xffffff1a))
                                .text_size(t.s(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(0xf5f5f7))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xffffff2b)).text_color(rgb(0xffffff)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.reset_sub_sync_all(cx);
                                }))
                                .child("Sıfırla"),
                        ),
                ),
        )
        .child(div().h(px(1.0)).w_full().bg(rgba(0xffffff10)))
        // 4. Embedded-to-Online Anchor Auto-Sync
        .child(
            div()
                .flex()
                .flex_col()
                .gap(t.s(7.5))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(t.s(8.0))
                        .child(
                            div()
                                .text_size(t.s(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgba(0xf5f5f770))
                                .child("OTOMATİK REFERANS HİZALAMA"),
                        )
                        .child(
                            div()
                                .id("cinema-sub-anchor-auto-sync")
                                .px(t.s(10.5))
                                .py(t.s(5.5))
                                .rounded(px(8.0))
                                .bg(if anchor_busy {
                                    rgba(0xffffff14)
                                } else {
                                    rgba(0xffffff1c)
                                })
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if anchor_busy {
                                    rgba(0xf5f5f78c)
                                } else {
                                    rgb(0xf5f5f7)
                                })
                                .when(!anchor_busy, |btn| {
                                    btn.cursor_pointer()
                                        .hover(|s| s.bg(rgba(0xffffff2c)).text_color(rgb(0xffffff)))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.run_embedded_anchor_auto_sync(cx);
                                        }))
                                })
                                .child(if anchor_busy {
                                    "Gömülü parça analiz ediliyor..."
                                } else {
                                    "Gömülü EN ile Otomatik Senkronla"
                                }),
                        ),
                )
                .when_some(anchor_result, |col, res| {
                    let mut summary = format!(
                        "Güven %{} · Kayma {:+.2}s",
                        res.confidence_pct, res.offset_b
                    );
                    if let Some(ref note) = res.suggested_fps_note {
                        let trimmed = note.trim();
                        if !trimmed.is_empty() {
                            summary.push_str(&format!(" · {trimmed}"));
                        }
                    }
                    col.child(
                        div()
                            .id("cinema-sub-anchor-result-bar")
                            .px(t.s(11.0))
                            .py(t.s(7.5))
                            .rounded(px(8.0))
                            .bg(rgba(0xffffff0f))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(t.s(10.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(t.s(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(0xf5f5f7))
                                    .child(summary),
                            )
                            .child(
                                div()
                                    .id("cinema-sub-anchor-apply")
                                    .flex_shrink_0()
                                    .px(t.s(11.0))
                                    .py(px(4.5))
                                    .rounded_full()
                                    .bg(rgb(0xf5f5f7))
                                    .text_size(t.s(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(0x09090c))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgb(0xffffff)))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.apply_anchor_sync_result(cx);
                                    }))
                                    .child("Uygula"),
                            ),
                    )
                }),
        )
        .child(div().h(px(1.0)).w_full().bg(rgba(0xffffff10)))
        // 5. Interactive "Bu Replik Şimdi Söylendi" Cue Scrubber + 2-Point Affine Drift Calibrator
        .child(
            div()
                .flex()
                .flex_col()
                .gap(t.s(6.5))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(t.s(8.0))
                        .child(
                            div()
                                .text_size(t.s(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgba(0xf5f5f770))
                                .child("BU REPLİK ŞİMDİ SÖYLENDİ"),
                        )
                        .child(
                            div()
                                .text_size(t.s(10.0))
                                .text_color(rgba(0xf5f5f766))
                                .child("Satıra tıkla = anında hizala"),
                        ),
                )
                .when_some(point_a, |col, (t_sub1, _t_vid1)| {
                    let ts_a = format_cinema_timestamp(t_sub1, t_sub1 >= 3600.0);
                    col.child(
                        div()
                            .id("cinema-sub-point-a-banner")
                            .px(t.s(10.5))
                            .py(t.s(7.0))
                            .rounded(px(8.0))
                            .bg(rgba(0xffffff12))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(t.s(8.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(t.s(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(0xf5f5f7))
                                    .child(format!(
                                        "Nokta A kilitli — 60 sn+ ileriden Nokta B seç ([{ts_a}])"
                                    )),
                            )
                            .child(
                                div()
                                    .id("cinema-sub-point-cancel")
                                    .flex_shrink_0()
                                    .px(t.s(8.5))
                                    .py(px(3.5))
                                    .rounded(px(6.0))
                                    .bg(rgba(0xffffff18))
                                    .text_size(t.s(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(0xf5f5f7))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgba(0xffffff2b)))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.clear_sub_sync_points(cx);
                                    }))
                                    .child("İptal"),
                            ),
                    )
                })
                .when(nearby_cues.is_empty(), |col| {
                    col.child(
                        div()
                            .py(t.s(6.0))
                            .text_size(t.s(11.0))
                            .text_color(rgba(0xf5f5f778))
                            .child(
                                "Yakın replik bulunamadı — önce çevrimiçi, AI veya yerel bir altyazı yükleyin.",
                            ),
                    )
                })
                .children(nearby_cues.into_iter().take(5).map(|(cue_idx, cue)| {
                    let cue_start = cue.start_sec;
                    let ts = format_cinema_timestamp(cue_start, cue_start >= 3600.0);
                    let preview = sanitize_cue_preview_line(&cue.text);
                    let has_a = point_a.is_some();

                    div()
                        .id(SharedString::from(format!("cinema-sync-cue-{cue_idx}")))
                        .px(t.s(9.5))
                        .py(t.s(6.5))
                        .rounded(px(8.0))
                        .bg(rgba(0xffffff0a))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(t.s(8.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xffffff18)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.snap_sub_to_cue_now(cue_start, cx);
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(7.0))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(t.s(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgba(0xf5f5f78c))
                                        .child(format!("[{ts}]")),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(t.s(11.5))
                                        .text_color(rgb(0xf5f5f7))
                                        .child(preview),
                                ),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!(
                                    "cinema-sync-cue-pt-{cue_idx}"
                                )))
                                .flex_shrink_0()
                                .px(t.s(8.0))
                                .py(px(3.0))
                                .rounded(px(6.0))
                                .bg(if has_a {
                                    rgb(0xf5f5f7).into()
                                } else {
                                    rgba(0xffffff14)
                                })
                                .text_size(t.s(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if has_a {
                                    rgb(0x09090c)
                                } else {
                                    rgba(0xf5f5f7e6)
                                })
                                .cursor_pointer()
                                .hover(move |s| {
                                    if has_a {
                                        s.bg(rgb(0xffffff))
                                    } else {
                                        s.bg(rgba(0xffffff28)).text_color(rgb(0xffffff))
                                    }
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|_, _, _, cx| {
                                        cx.stop_propagation();
                                    }),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if has_a {
                                        this.apply_sub_sync_point_b(cue_start, cx);
                                    } else {
                                        this.mark_sub_sync_point_a(cue_start, cx);
                                    }
                                }))
                                .child(if has_a {
                                    "Nokta B Uygula"
                                } else {
                                    "Nokta A"
                                }),
                        )
                })),
        )
        .into_any_element()
}

fn render_cinema_sub_tab_appearance(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let mpv = &app.mpv_state;

    div()
        .px(t.s(16.0))
        .py(t.s(14.0))
        .flex()
        .flex_col()
        .gap(t.s(13.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(t.s(7.0))
                .child(
                    div()
                        .text_size(t.s(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgba(0xf5f5f770))
                        .child("TİPOGRAFİ STİLİ"),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap(t.s(6.0))
                        .children(SubStylePreset::all().iter().map(|&preset| {
                            let active = mpv.sub_style == preset;
                            div()
                                .id(SharedString::from(format!(
                                    "cinema-sub-style-{}",
                                    preset.label_en()
                                )))
                                .px(t.s(12.0))
                                .py(t.s(6.5))
                                .rounded(px(8.0))
                                .bg(if active {
                                    rgb(0xf5f5f7).into()
                                } else {
                                    rgba(0xffffff12)
                                })
                                .text_size(t.s(11.5))
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if active {
                                    rgb(0x09090c)
                                } else {
                                    rgb(0xf5f5f7)
                                })
                                .cursor_pointer()
                                .hover(move |s| {
                                    if active {
                                        s.bg(rgb(0xffffff))
                                    } else {
                                        s.bg(rgba(0xffffff20))
                                    }
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.mpv_apply_sub_style(preset, cx);
                                }))
                                .child(preset.label_tr())
                        })),
                ),
        )
        .child(div().h(px(1.0)).w_full().bg(rgba(0xffffff10)))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(t.s(12.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(6.0))
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .text_color(rgba(0xf5f5f799))
                                .child(format!("Boyut {:.1}x", app.config.sub_scale)),
                        )
                        .child(
                            div()
                                .id("cinema-sub-scale-down")
                                .px(t.s(9.0))
                                .py(t.s(4.5))
                                .rounded(px(7.0))
                                .bg(rgba(0xffffff12))
                                .text_size(t.s(11.5))
                                .text_color(rgb(0xf5f5f7))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xffffff22)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mpv_adjust_sub_scale(-0.1, cx);
                                }))
                                .child("-"),
                        )
                        .child(
                            div()
                                .id("cinema-sub-scale-up")
                                .px(t.s(9.0))
                                .py(t.s(4.5))
                                .rounded(px(7.0))
                                .bg(rgba(0xffffff12))
                                .text_size(t.s(11.5))
                                .text_color(rgb(0xf5f5f7))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xffffff22)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mpv_adjust_sub_scale(0.1, cx);
                                }))
                                .child("+"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(6.0))
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .text_color(rgba(0xf5f5f799))
                                .child(format!("Konum {}%", app.config.sub_pos)),
                        )
                        .child(
                            div()
                                .id("cinema-sub-pos-up")
                                .px(t.s(9.0))
                                .py(t.s(4.5))
                                .rounded(px(7.0))
                                .bg(rgba(0xffffff12))
                                .text_size(t.s(11.5))
                                .text_color(rgb(0xf5f5f7))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xffffff22)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mpv_adjust_sub_pos(-2, cx);
                                }))
                                .child("Yukarı"),
                        )
                        .child(
                            div()
                                .id("cinema-sub-pos-down")
                                .px(t.s(9.0))
                                .py(t.s(4.5))
                                .rounded(px(7.0))
                                .bg(rgba(0xffffff12))
                                .text_size(t.s(11.5))
                                .text_color(rgb(0xf5f5f7))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xffffff22)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mpv_adjust_sub_pos(2, cx);
                                }))
                                .child("Aşağı"),
                        ),
                ),
        )
        .into_any_element()
}

/// Pure-white Skip Intro pill anchored cleanly above the bottom scrim (`104px` when HUD visible).
fn render_skip_intro_pill(
    seg: &crate::core::subtitles::SkipSegment,
    hud_visible: bool,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let bottom_offset = if hud_visible { t.s(104.0) } else { t.s(36.0) };

    div()
        .id("cinema-skip-intro-pill")
        .absolute()
        .right(t.s(26.0))
        .bottom(bottom_offset)
        .h(t.s(38.0))
        .px(t.s(16.0))
        .rounded_full()
        .bg(rgb(0xf5f5f7))
        .shadow(t.modal_shadow())
        .flex()
        .flex_row()
        .items_center()
        .gap(t.s(8.0))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(0xffffff)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
            }),
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.trigger_skip_active_segment(cx);
        }))
        .child(
            div()
                .text_size(t.s(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(0x09090c))
                .child(seg.kind.label_tr()),
        )
        .child(icon_skip_forward(t.s(13.0), rgb(0x09090c)))
        .into_any_element()
}

/// Netflix x Apple TV+ Up-Next Episode Card (`356px`, `112x63` 16:9 still thumbnail).
fn render_up_next_card(
    app: &AetherApp,
    next_ep: &crate::api::stremio::EpisodeInfo,
    remaining_secs: f64,
    hud_visible: bool,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let bottom_offset = if hud_visible { t.s(104.0) } else { t.s(36.0) };
    let countdown_opt = app.up_next_countdown_remaining_secs();
    let header_label = match countdown_opt {
        Some(secs) => format!("SONRAKİ BÖLÜM · {secs}s"),
        None => "SONRAKİ BÖLÜM".to_string(),
    };
    let progress = match countdown_opt {
        Some(secs) => ((10.0 - secs as f32) / 10.0).clamp(0.05, 1.0),
        None => ((20.0 - remaining_secs as f32) / 20.0).clamp(0.05, 1.0),
    };

    let still_url = next_ep
        .thumbnail
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let fallback_art_url = app.now_playing_meta.as_ref().and_then(|meta| {
        meta.background
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| metahub_background_url(&meta.id))
            .or_else(|| {
                meta.poster
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
    });
    let ep_badge = format!("S{} E{}", next_ep.season, next_ep.episode);
    let badge_sz = t.s(11.0);
    let make_thumb_fallback = {
        let fb_url = fallback_art_url.clone();
        let ep_badge_lbl = ep_badge.clone();
        move || {
            let label_overlay = div()
                .absolute()
                .inset_0()
                .bg(rgba(0x09090c73))
                .flex()
                .items_center()
                .justify_center()
                .text_size(badge_sz)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgba(0xf5f5f7e6))
                .child(ep_badge_lbl.clone());

            if let Some(ref url) = fb_url {
                div()
                    .relative()
                    .size_full()
                    .bg(rgb(0x181b24))
                    .child(
                        img(url.clone())
                            .size_full()
                            .object_fit(ObjectFit::Cover)
                            .opacity(0.55)
                            .with_fallback(move || {
                                div().size_full().bg(rgb(0x181b24)).into_any_element()
                            }),
                    )
                    .child(label_overlay)
                    .into_any_element()
            } else {
                div()
                    .relative()
                    .size_full()
                    .bg(rgb(0x181b24))
                    .child(label_overlay)
                    .into_any_element()
            }
        }
    };

    div()
        .id("cinema-up-next-card")
        .absolute()
        .right(t.s(26.0))
        .bottom(bottom_offset)
        .w(t.s(356.0))
        .p(t.s(14.0))
        .rounded(px(16.0))
        .bg(rgba(0x111319ee))
        .border_1()
        .border_color(rgba(0xffffff1a))
        .shadow(t.modal_shadow())
        .flex()
        .flex_col()
        .gap(t.s(10.0))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
            }),
        )
        // Eyebrow header
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(t.s(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgba(0xf5f5f799))
                        .child(header_label),
                )
                .child(
                    cinema_icon_btn(
                        "cinema-up-next-close-x",
                        t.s(22.0),
                        false,
                        icon_close(t.s(10.5), rgba(0xf5f5f78c)),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.up_next_dismissed = true;
                        this.up_next_countdown_started_at = None;
                        cx.notify();
                    })),
                ),
        )
        // 112x63 16:9 still thumbnail + Episode title & concise overview
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(11.0))
                .child(
                    div()
                        .relative()
                        .w(t.s(112.0))
                        .h(t.s(63.0))
                        .flex_shrink_0()
                        .rounded(px(8.0))
                        .overflow_hidden()
                        .bg(rgb(0x181b24))
                        .map(|thumb| {
                            if let Some(url) = still_url {
                                let on_loading = make_thumb_fallback.clone();
                                let on_error = make_thumb_fallback;
                                thumb.child(
                                    img(url)
                                        .size_full()
                                        .object_fit(ObjectFit::Cover)
                                        .with_loading(move || on_loading())
                                        .with_fallback(move || on_error()),
                                )
                            } else {
                                thumb.child(make_thumb_fallback())
                            }
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.5))
                        .child(
                            div()
                                .text_size(t.s(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(0xf5f5f7))
                                .truncate()
                                .child(format!(
                                    "S{} E{} · {}",
                                    next_ep.season,
                                    next_ep.episode,
                                    decode_html_entities(&next_ep.title)
                                )),
                        )
                        .when_some(next_ep.overview.as_ref(), |el, ov| {
                            let cleaned = decode_html_entities(&app.display_text_tr(ov));
                            if cleaned.trim().is_empty() {
                                el
                            } else {
                                el.child(
                                    div()
                                        .text_size(t.s(11.0))
                                        .text_color(rgba(0xf5f5f78c))
                                        .truncate()
                                        .child(truncate_words(&cleaned, 68)),
                                )
                            }
                        }),
                ),
        )
        // Slim countdown progress bar
        .child(
            div()
                .w_full()
                .h(px(3.0))
                .rounded_full()
                .bg(rgba(0xffffff21))
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(gpui::relative(progress))
                        .rounded_full()
                        .bg(rgb(0xf5f5f7)),
                ),
        )
        // Actions: İptal & Şimdi İzle
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(t.s(8.0))
                .child(
                    div()
                        .id("cinema-up-next-dismiss")
                        .px(t.s(13.0))
                        .py(t.s(6.5))
                        .rounded_full()
                        .bg(rgba(0xffffff14))
                        .text_color(rgba(0xf5f5f7dc))
                        .text_size(t.s(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xffffff24)).text_color(rgb(0xffffff)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.up_next_dismissed = true;
                            this.up_next_countdown_started_at = None;
                            cx.notify();
                        }))
                        .child("İptal"),
                )
                .child(
                    div()
                        .id("cinema-up-next-play")
                        .px(t.s(14.5))
                        .py(t.s(6.5))
                        .rounded_full()
                        .bg(rgb(0xf5f5f7))
                        .text_color(rgb(0x09090c))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(6.0))
                        .text_size(t.s(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(0xffffff)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.play_next_episode(cx);
                        }))
                        .child(icon_play(t.s(10.5), rgb(0x09090c)))
                        .child("Şimdi İzle"),
                ),
        )
        .into_any_element()
}

/// Netflix-style Post-Play Movie Recommendations Card (`w: 388px`, bottom-right frosted glass).
/// Shows the selected similar movie (`64×96` poster, title, IMDb, year/runtime, 2-line TR synopsis),
/// optional #2 quick-swap chip calling `select_movie_post_play_index`, and `İptal` / `İncele` / `Hemen İzle`.
fn render_movie_post_play_card(
    app: &AetherApp,
    candidates: &[MetaSummary],
    hud_visible: bool,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let bottom_offset = if hud_visible { t.s(104.0) } else { t.s(36.0) };
    let selected_idx = app
        .movie_post_play_index
        .min(candidates.len().saturating_sub(1));
    let chosen = &candidates[selected_idx];

    let title = decode_html_entities(chosen.name.trim());
    let poster_url = chosen
        .poster
        .clone()
        .or_else(|| metahub_poster_url(&chosen.id));

    let mut meta_parts: Vec<String> = Vec::new();
    if let Some(ref imdb) = chosen.imdb_rating {
        let trimmed = imdb.trim();
        if !trimmed.is_empty() {
            meta_parts.push(format!("IMDb {trimmed}"));
        }
    }
    if let Some(ref y) = chosen.release_info {
        let short_y: String = y.trim().chars().take(4).collect();
        if !short_y.is_empty() {
            meta_parts.push(short_y);
        }
    }
    if let Some(ref rt) = chosen.runtime {
        let formatted = format_runtime_tr(rt);
        if !formatted.is_empty() {
            meta_parts.push(formatted);
        }
    }
    let facts_line = meta_parts.join(" · ");

    let synopsis = chosen
        .description
        .as_deref()
        .map(sanitize_synopsis_source)
        .filter(|s| !s.is_empty())
        .map(|raw| truncate_words(&app.display_text_tr(&raw), 118));

    let alt_candidate = if candidates.len() > 1 {
        let alt_idx = (selected_idx + 1) % candidates.len();
        let alt_title = truncate_words(&decode_html_entities(candidates[alt_idx].name.trim()), 26);
        Some((alt_idx, alt_title))
    } else {
        None
    };

    let detail_mt = chosen.media_type.clone();
    let detail_id = chosen.id.clone();

    div()
        .id("cinema-movie-post-play-card")
        .absolute()
        .right(t.s(26.0))
        .bottom(bottom_offset)
        .w(t.s(388.0))
        .max_w(gpui::relative(0.92))
        .p(t.s(15.0))
        .rounded(px(16.0))
        .bg(rgba(0x111319f0))
        .border_1()
        .border_color(rgba(0xffffff1a))
        .shadow(t.modal_shadow())
        .flex()
        .flex_col()
        .gap(t.s(11.0))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
            }),
        )
        // Eyebrow header + close button
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(t.s(8.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(t.accent))
                        .child(
                            div()
                                .text_size(t.s(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgba(0xf5f5f799))
                                .child("SIRADAKİ ÖNERİ"),
                        ),
                )
                .child(
                    cinema_icon_btn(
                        "cinema-post-play-close-x",
                        t.s(22.0),
                        false,
                        icon_close(t.s(10.5), rgba(0xf5f5f78c)),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.dismiss_movie_post_play(cx);
                    })),
                ),
        )
        // 64x96 poster + title + IMDb/year/runtime + 2-line TR synopsis
        .child(
            div()
                .flex()
                .flex_row()
                .items_start()
                .gap(t.s(12.0))
                .child(
                    div()
                        .w(t.s(64.0))
                        .h(t.s(96.0))
                        .flex_shrink_0()
                        .rounded(px(8.0))
                        .overflow_hidden()
                        .bg(rgb(0x181b24))
                        .border_1()
                        .border_color(rgba(0xffffff14))
                        .when_some(poster_url, |el, url| {
                            el.child(
                                img(url)
                                    .size_full()
                                    .object_fit(ObjectFit::Cover)
                                    .with_loading(|| {
                                        div().size_full().bg(rgb(0x181b24)).into_any_element()
                                    })
                                    .with_fallback(|| {
                                        div().size_full().bg(rgb(0x181b24)).into_any_element()
                                    }),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(t.s(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(0xf5f5f7))
                                .truncate()
                                .child(title),
                        )
                        .when(!facts_line.is_empty(), |col| {
                            col.child(
                                div()
                                    .text_size(t.s(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgba(0xf5f5f799))
                                    .truncate()
                                    .child(facts_line),
                            )
                        })
                        .when_some(synopsis, |col, syn| {
                            col.child(
                                div()
                                    .pt(px(2.0))
                                    .text_size(t.s(11.5))
                                    .line_height(t.s(16.5))
                                    .text_color(rgba(0xf5f5f7bf))
                                    .line_clamp(2)
                                    .child(syn),
                            )
                        }),
                ),
        )
        // Optional #2 quick-swap chip row
        .when_some(alt_candidate, |card, (alt_idx, alt_title)| {
            card.child(
                div()
                    .pt(t.s(8.0))
                    .border_t_1()
                    .border_color(rgba(0xffffff10))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(t.s(8.0))
                    .child(
                        div()
                            .text_size(t.s(10.5))
                            .text_color(rgba(0xf5f5f778))
                            .child("Alternatif"),
                    )
                    .child(
                        div()
                            .id("cinema-post-play-swap-chip")
                            .max_w(t.s(264.0))
                            .px(t.s(9.0))
                            .py(px(4.0))
                            .rounded_full()
                            .bg(rgba(0xffffff10))
                            .border_1()
                            .border_color(rgba(0xffffff18))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgba(0xffffff1f)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_movie_post_play_index(alt_idx, cx);
                            }))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(t.s(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgba(0xf5f5f7e0))
                                    .child(alt_title),
                            )
                            .child(icon_chevron_right(t.s(10.5), rgba(0xf5f5f799))),
                    ),
            )
        })
        // Actions: İptal, İncele, Hemen İzle
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(t.s(7.0))
                .child(
                    div()
                        .id("cinema-post-play-dismiss")
                        .px(t.s(12.0))
                        .py(t.s(6.5))
                        .rounded_full()
                        .bg(rgba(0x00000000))
                        .text_color(rgba(0xf5f5f7a6))
                        .text_size(t.s(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xffffff14)).text_color(rgb(0xffffff)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.dismiss_movie_post_play(cx);
                        }))
                        .child("İptal"),
                )
                .child(
                    div()
                        .id("cinema-post-play-detail")
                        .px(t.s(13.0))
                        .py(t.s(6.5))
                        .rounded_full()
                        .bg(rgba(0xffffff14))
                        .text_color(rgba(0xf5f5f7e6))
                        .text_size(t.s(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xffffff24)).text_color(rgb(0xffffff)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.dismiss_movie_post_play(cx);
                            this.exit_player_to_previous(Some(window), true, cx);
                            this.open_detail(detail_mt.clone(), detail_id.clone(), cx);
                        }))
                        .child("İncele"),
                )
                .child(
                    div()
                        .id("cinema-post-play-watch-now")
                        .px(t.s(14.5))
                        .py(t.s(6.5))
                        .rounded_full()
                        .bg(rgb(0xf5f5f7))
                        .text_color(rgb(0x09090c))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(6.0))
                        .text_size(t.s(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(0xffffff)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.play_movie_post_play_candidate(selected_idx, cx);
                        }))
                        .child(icon_play(t.s(10.5), rgb(0x09090c)))
                        .child("Hemen İzle"),
                ),
        )
        .into_any_element()
}

/// Non-intrusive bottom-right final-15s Sleep Timer pill (`Uyku zamanlayıcısı · {s} sn` + `+15 dk` + `İptal`).
fn render_sleep_timer_pill(
    remaining_secs: u64,
    hud_visible: bool,
    extra_bottom_offset: f32,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let base_offset = if hud_visible { 104.0 } else { 36.0 };
    let bottom_offset = t.s(base_offset + extra_bottom_offset);

    div()
        .id("cinema-sleep-timer-pill")
        .absolute()
        .right(t.s(26.0))
        .bottom(bottom_offset)
        .h(t.s(38.0))
        .pl(t.s(13.0))
        .pr(t.s(6.5))
        .rounded_full()
        .bg(rgba(0x111319ee))
        .border_1()
        .border_color(rgba(0xffffff1a))
        .shadow(t.modal_shadow())
        .flex()
        .flex_row()
        .items_center()
        .gap(t.s(8.0))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
            }),
        )
        .child(
            div()
                .w(px(6.0))
                .h(px(6.0))
                .rounded_full()
                .bg(rgba(0xf59e0bff)),
        )
        .child(
            div()
                .text_size(t.s(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(0xf5f5f7))
                .child(format!("Uyku zamanlayıcısı · {remaining_secs} sn")),
        )
        .child(
            div()
                .id("cinema-sleep-pill-extend")
                .px(t.s(9.5))
                .py(px(4.5))
                .rounded_full()
                .bg(rgb(0xf5f5f7))
                .text_size(t.s(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(0x09090c))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(0xffffff)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.extend_sleep_timer_15m(cx);
                }))
                .child("+15 dk"),
        )
        .child(
            div()
                .id("cinema-sleep-pill-cancel")
                .px(t.s(9.0))
                .py(px(4.5))
                .rounded_full()
                .bg(rgba(0xffffff16))
                .text_size(t.s(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgba(0xf5f5f7dc))
                .cursor_pointer()
                .hover(|s| s.bg(rgba(0xffffff28)).text_color(rgb(0xffffff)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_sleep_timer(SleepTimerMode::Off, cx);
                }))
                .child("İptal"),
        )
        .into_any_element()
}

/// Compact floating HUD progress capsule shown bottom-right above the scrim (`104px` when HUD visible)
/// ONLY while AI subtitle translation is running and `Altyazı Stüdyosu` is closed.
fn render_ai_progress_hud_pill(
    app: &AetherApp,
    hud_visible: bool,
    extra_bottom_offset: f32,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let base_offset = if hud_visible { 104.0 } else { 36.0 };
    let bottom_offset = t.s(base_offset + extra_bottom_offset);
    let label = if let Some(ref p) = app.ai_sub_progress {
        if p.total_cues > 0 {
            format!(
                "AI Çeviri %{} · {}/{}",
                p.percent, p.translated_cues, p.total_cues
            )
        } else {
            "AI Çeviri hazırlanıyor...".to_string()
        }
    } else {
        "AI Çeviri başlatılıyor...".to_string()
    };

    div()
        .id("cinema-ai-hud-pill")
        .absolute()
        .right(t.s(26.0))
        .bottom(bottom_offset)
        .h(t.s(36.0))
        .pl(t.s(13.0))
        .pr(t.s(6.0))
        .rounded_full()
        .bg(rgba(0x111319eb))
        .border_1()
        .border_color(rgba(0xffffff1a))
        .shadow(t.modal_shadow())
        .flex()
        .flex_row()
        .items_center()
        .gap(t.s(9.0))
        .cursor_pointer()
        .hover(|s| s.bg(rgba(0x181b24f2)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
            }),
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.close_all_player_popovers();
            this.sub_studio_open = true;
            this.sub_studio_tab = SubStudioTab::Subtitles;
            this.wake_player_hud(cx);
            cx.notify();
        }))
        .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(t.accent))
        .child(
            div()
                .text_size(t.s(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(0xf5f5f7))
                .child(label),
        )
        .child(
            div()
                .id("cinema-ai-hud-cancel")
                .px(t.s(9.0))
                .py(px(4.0))
                .rounded_full()
                .bg(rgba(0xffffff16))
                .text_size(t.s(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgba(0xf5f5f7dc))
                .cursor_pointer()
                .hover(|s| s.bg(rgba(0xffffff28)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.cancel_ai_subtitle_translation(cx);
                }))
                .child("İptal"),
        )
        .into_any_element()
}

// ============================================================================
// LAYER 4: FEATHERED BOTTOM EDGE SCRIM + BORDERLESS FLOATING TRANSPORT BAR
// ============================================================================

fn render_bottom_cinema_bar(
    app: &AetherApp,
    t: &ThemeTokens,
    is_fullscreen: bool,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let mpv = &app.mpv_state;
    let (effective_pos, duration) = effective_cinema_timeline(app);
    let force_hours = duration >= 3600.0;

    let base_ratio = if duration > 0.0 {
        (effective_pos / duration).clamp(0.0, 1.0)
    } else {
        mpv.progress_ratio()
    };
    let display_ratio = app.seek_preview_ratio.unwrap_or(base_ratio).clamp(0.0, 1.0);
    let display_time = if duration > 0.0 {
        display_ratio * duration
    } else {
        effective_pos
    };

    let time_left_str = format_cinema_timestamp(display_time, force_hours);
    let time_right_str = format_cinema_timestamp(duration, force_hours);

    let cache_ratio = if duration > 0.0 {
        let boost = if mpv.cache_buffering_state > 0 {
            (mpv.cache_buffering_state as f64 / 100.0) * 0.12
        } else if mpv.playing || app.demo_player_mode.is_some() {
            0.09
        } else {
            0.0
        };
        (display_ratio + boost).clamp(display_ratio, 1.0) as f32
    } else {
        0.0
    };

    let chapter_ratios: Vec<f32> = if duration > 0.0 && !mpv.chapters.is_empty() {
        mpv.chapters
            .iter()
            .filter_map(|c| {
                let r = c.time / duration;
                if r > 0.02 && r < 0.98 {
                    Some(r as f32)
                } else {
                    None
                }
            })
            .collect()
    } else if app.demo_player_mode.is_some() {
        vec![0.16, 0.38, 0.64, 0.84]
    } else {
        Vec::new()
    };

    let bookmarks = app.current_video_bookmarks();
    let bookmark_ratios: Vec<f32> = if duration > 0.0 && !bookmarks.is_empty() {
        bookmarks
            .iter()
            .filter_map(|bm| {
                let r = bm.position_sec / duration;
                if r.is_finite() && (0.0..=1.0).contains(&r) {
                    Some(r as f32)
                } else {
                    None
                }
            })
            .collect()
    } else {
        Vec::new()
    };

    let scrub_active = app.seek_hover_ratio.is_some() || app.dragging_seek;
    let track_h: f32 = if scrub_active { 6.0 } else { 3.0 };
    let thumb_sz: f32 = if app.dragging_seek { 14.0 } else { 12.0 };
    let track_hit_h: f32 = 22.0;

    let seek_bounds_cell: Rc<Cell<Option<Bounds<Pixels>>>> = app.seekbar_bounds.clone();
    let vol_bounds_cell: Rc<Cell<Option<Bounds<Pixels>>>> = app.volume_bounds.clone();

    let effective_vol = if mpv.muted {
        0.0
    } else {
        mpv.volume.clamp(0.0, 200.0)
    };
    let vol_ratio = (effective_vol / 200.0).clamp(0.0, 1.0) as f32;
    let is_vol_overdrive = !mpv.muted && mpv.volume > 100.0;
    let vol_fill_color: Rgba = if is_vol_overdrive {
        rgba(0xf59e0bff)
    } else {
        rgb(0xffffff).into()
    };
    let vol_knob_sz: f32 = 10.0;

    let is_paused_or_stopped = mpv.paused || (!mpv.playing && !app.has_active_player_video());
    let is_trailer = app.playing_trailer;

    let has_episodes = !is_trailer
        && app
            .now_playing_meta
            .as_ref()
            .or(app.detail_meta.as_ref())
            .map(|m| !m.episodes.is_empty())
            .unwrap_or(false);

    let active_quality_tag = app
        .now_playing_stream
        .as_ref()
        .filter(|s| s.meta.resolution != Resolution::Unknown)
        .map(|s| s.meta.resolution.label().to_string())
        .or_else(|| resolution_tag(mpv.width, mpv.height));
    let sources_btn_label = match active_quality_tag {
        Some(tag) => format!("Kaynaklar · {tag}"),
        None => "Kaynaklar".to_string(),
    };

    let sub_is_active = app.sub_active_index.is_some() || mpv.active_sid.is_some();
    let settings_open =
        app.player_settings_open || app.shader_popover_open || app.audio_popover_open;

    let hover_ratio_for_tooltip = app.seek_preview_ratio.or(app.seek_hover_ratio);

    div()
        .id("cinema-bottom-scrim")
        .absolute()
        .bottom_0()
        .left_0()
        .right_0()
        .h(t.s(164.0))
        // Stacked 2-layer non-interactive feathered exponential bottom scrim
        .child(
            div()
                .absolute()
                .inset_0()
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(rgba(0x00000000), 0.0),
                    linear_color_stop(rgba(0x00000099), 1.0),
                )),
        )
        .child(
            div()
                .absolute()
                .bottom_0()
                .left_0()
                .right_0()
                .h(t.s(92.0))
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(rgba(0x00000000), 0.0),
                    linear_color_stop(rgba(0x000000a8), 1.0),
                )),
        )
        // Borderless floating seekbar + transport controls directly inside the feathered scrim
        .child(
            div()
                .id("cinema-bottom-controls")
                .absolute()
                .bottom_0()
                .left_0()
                .right_0()
                .px(t.s(28.0))
                .pb(t.s(18.0))
                .flex()
                .flex_col()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }),
                )
                .on_scroll(cx.listener(|_, _, _, cx| {
                    cx.stop_propagation();
                }))
                // 1. Apple TV+ x uosc Expanding Full-Width Scrub Timeline
                .child(
                    div()
                        .id("cinema-seekbar-hitarea")
                        .w_full()
                        .h(px(track_hit_h))
                        .relative()
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, ev: &MouseDownEvent, _window, cx| {
                                cx.stop_propagation();
                                this.start_seek_drag(ev, cx);
                            }),
                        )
                        .child(
                            canvas(
                                move |bounds, _, _| {
                                    seek_bounds_cell.set(Some(bounds));
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        )
                        // Visual track rail (3px idle -> 6px on hover/drag)
                        .child(
                            div()
                                .w_full()
                                .h(px(track_h))
                                .rounded_full()
                                .bg(rgba(0xffffff38))
                                .relative()
                                .overflow_hidden()
                                // Buffered fill
                                .child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top_0()
                                        .bottom_0()
                                        .w(gpui::relative(cache_ratio))
                                        .rounded_full()
                                        .bg(rgba(0xffffff61)),
                                )
                                // Crisp white played progress fill
                                .child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top_0()
                                        .bottom_0()
                                        .w(gpui::relative(display_ratio as f32))
                                        .rounded_full()
                                        .bg(rgb(0xffffff)),
                                )
                                // Subtle dark chapter seams
                                .children(chapter_ratios.into_iter().map(|r| {
                                    div()
                                        .absolute()
                                        .left(gpui::relative(r))
                                        .top_0()
                                        .bottom_0()
                                        .w(px(1.5))
                                        .bg(rgba(0x00000099))
                                })),
                        )
                        // Subtle 3x8px amber/accent scene bookmark markers along the seek bar
                        .children(bookmark_ratios.into_iter().map(|r| {
                            div()
                                .absolute()
                                .left(gpui::relative(r))
                                .ml(px(-1.5))
                                .top(px((track_hit_h - 8.0) * 0.5))
                                .w(px(3.0))
                                .h(px(8.0))
                                .rounded(px(1.5))
                                .bg(rgba(0xf59e0bf2))
                        }))
                        // Scrubber thumb: HIDDEN at rest, crisp 12px white circle (14px dragging) ONLY on hover/drag
                        .when(scrub_active, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .left(gpui::relative(display_ratio as f32))
                                    .ml(px(-thumb_sz * 0.5))
                                    .top(px((track_hit_h - thumb_sz) * 0.5))
                                    .w(px(thumb_sz))
                                    .h(px(thumb_sz))
                                    .rounded_full()
                                    .bg(rgb(0xffffff))
                                    .shadow(t.card_shadow()),
                            )
                        })
                        // Hover / Drag borderless timestamp + bookmark/chapter title capsule floating above cursor
                        .when_some(
                            hover_ratio_for_tooltip.filter(|_| duration > 0.0),
                            |el, hr| {
                                let preview_secs = hr.clamp(0.0, 1.0) * duration;
                                let (preview_lbl, has_chapter_title) = format_seek_hover_label(
                                    &mpv.chapters,
                                    &bookmarks,
                                    duration,
                                    preview_secs,
                                    force_hours,
                                );
                                let clamped_pos = if has_chapter_title {
                                    hr.clamp(0.08, 0.92) as f32
                                } else {
                                    hr.clamp(0.04, 0.96) as f32
                                };
                                let est_w = (preview_lbl.chars().count() as f32 * 6.4 + 18.0)
                                    .clamp(56.0, 260.0);
                                el.child(
                                    div()
                                        .absolute()
                                        .left(gpui::relative(clamped_pos))
                                        .ml(t.s(-est_w * clamped_pos))
                                        .top(px(-30.0))
                                        .max_w(t.s(260.0))
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .rounded(px(6.0))
                                        .bg(rgba(0x0b0c10e6))
                                        .text_size(t.s(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(0xf5f5f7))
                                        .truncate()
                                        .child(preview_lbl),
                                )
                            },
                        ),
                )
                // 2. Clean Tabular Timestamps Directly Below Timeline Ends
                .child(
                    div()
                        .w_full()
                        .mt(px(-5.0))
                        .mb(px(4.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .line_height(t.s(14.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgba(0xf5f5f7d9))
                                .child(time_left_str),
                        )
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .line_height(t.s(14.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgba(0xf5f5f799))
                                .child(time_right_str),
                        ),
                )
                // 3. Borderless Floating Bottom Transport Row (ZERO Bordered Pills)
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(t.s(12.0))
                        // Left Cluster: 42x42 Play/Pause, 36x36 -10/+10, Borderless Volume
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(4.0))
                                .child(
                                    cinema_icon_btn(
                                        "cinema-play-pause-btn",
                                        t.s(42.0),
                                        false,
                                        if is_paused_or_stopped {
                                            icon_play(t.s(21.0), rgb(0xffffff))
                                        } else {
                                            icon_pause(t.s(21.0), rgb(0xffffff))
                                        },
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.mpv_toggle_pause(cx);
                                    })),
                                )
                                .child(
                                    cinema_icon_btn(
                                        "cinema-seek-back-10",
                                        t.s(36.0),
                                        false,
                                        icon_skip_back_10(t.s(19.0), rgba(0xf5f5f7eb)),
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.mpv_seek_rel(-10.0, cx);
                                    })),
                                )
                                .child(
                                    cinema_icon_btn(
                                        "cinema-seek-fwd-10",
                                        t.s(36.0),
                                        false,
                                        icon_skip_fwd_10(t.s(19.0), rgba(0xf5f5f7eb)),
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.mpv_seek_rel(10.0, cx);
                                    })),
                                )
                                // Borderless Volume Group (ZERO outer capsule border!)
                                .child(
                                    div()
                                        .group("cinema-vol")
                                        .ml(t.s(4.0))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(t.s(6.0))
                                        .child(
                                            cinema_icon_btn(
                                                "cinema-mute-btn",
                                                t.s(36.0),
                                                false,
                                                icon_speaker(
                                                    t.s(18.0),
                                                    if mpv.muted {
                                                        t.status_err
                                                    } else {
                                                        rgba(0xf5f5f7eb)
                                                    },
                                                    mpv.muted,
                                                    effective_vol,
                                                ),
                                            )
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.mpv_toggle_mute(cx);
                                            })),
                                        )
                                        // Slim 76px horizontal volume slider (3px idle / 5px hover-drag, thumb on hover/drag)
                                        .child(
                                            div()
                                                .id("cinema-volume-hitarea")
                                                .w(t.s(76.0))
                                                .h(px(22.0))
                                                .relative()
                                                .flex()
                                                .items_center()
                                                .cursor_pointer()
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(
                                                        |this, ev: &MouseDownEvent, _window, cx| {
                                                            cx.stop_propagation();
                                                            this.start_volume_drag(ev, cx);
                                                        },
                                                    ),
                                                )
                                                .child(
                                                    canvas(
                                                        move |bounds, _, _| {
                                                            vol_bounds_cell.set(Some(bounds));
                                                        },
                                                        |_, _, _, _| {},
                                                    )
                                                    .absolute()
                                                    .inset_0(),
                                                )
                                                .child(
                                                    div()
                                                        .w_full()
                                                        .h(px(if app.dragging_volume {
                                                            5.0
                                                        } else {
                                                            3.0
                                                        }))
                                                        .group_hover("cinema-vol", |s| {
                                                            s.h(px(5.0))
                                                        })
                                                        .rounded_full()
                                                        .bg(rgba(0xffffff38))
                                                        .relative()
                                                        .overflow_hidden()
                                                        .child(
                                                            div()
                                                                .absolute()
                                                                .left_0()
                                                                .top_0()
                                                                .bottom_0()
                                                                .w(gpui::relative(vol_ratio))
                                                                .rounded_full()
                                                                .bg(vol_fill_color),
                                                        )
                                                        .child(
                                                            div()
                                                                .absolute()
                                                                .left(gpui::relative(0.5))
                                                                .top_0()
                                                                .bottom_0()
                                                                .w(px(1.0))
                                                                .bg(rgba(0x00000080)),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .absolute()
                                                        .left(gpui::relative(vol_ratio))
                                                        .ml(px(-vol_knob_sz * 0.5))
                                                        .top(px((22.0 - vol_knob_sz) * 0.5))
                                                        .w(px(vol_knob_sz))
                                                        .h(px(vol_knob_sz))
                                                        .rounded_full()
                                                        .bg(rgb(0xffffff))
                                                        .opacity(if app.dragging_volume {
                                                            1.0
                                                        } else {
                                                            0.0
                                                        })
                                                        .group_hover("cinema-vol", |s| {
                                                            s.opacity(1.0)
                                                        }),
                                                ),
                                        )
                                        // Quiet 11px volume readout ONLY while dragging volume
                                        .when(app.dragging_volume, |el| {
                                            el.child(
                                                div()
                                                    .ml(px(2.0))
                                                    .text_size(t.s(11.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(if is_vol_overdrive {
                                                        rgba(0xf59e0bff)
                                                    } else {
                                                        rgba(0xf5f5f7bf)
                                                    })
                                                    .child(if mpv.muted {
                                                        "0%".to_string()
                                                    } else {
                                                        format!("{:.0}%", effective_vol)
                                                    }),
                                            )
                                        }),
                                ),
                        )
                        // Right Cluster: Max 5 Calm Borderless Controls
                        // (Bölümler, Kaynaklar, Altyazı CC, Ayarlar Gear, Tam Ekran)
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(4.0))
                                // 1. Bölümler (series only, key E)
                                .when(has_episodes, |el| {
                                    el.child(
                                        cinema_icon_btn(
                                            "cinema-dock-episodes-btn",
                                            t.s(36.0),
                                            app.player_episodes_open,
                                            icon_episodes_list(t.s(18.0), rgb(0xf5f5f7)),
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_player_episodes_popover(cx);
                                        })),
                                    )
                                })
                                // 2. Kaynaklar (ALWAYS visible on non-trailer playback — opens/toggles Source & Episode Recovery Overlay)
                                .when(!is_trailer, |el| {
                                    let active = app.player_recovery_open || app.player_sources_open;
                                    el.child(
                                        div()
                                            .id("cinema-dock-sources-btn")
                                            .h(t.s(32.0))
                                            .px(t.s(10.5))
                                            .rounded(px(8.0))
                                            .bg(if active {
                                                rgba(0xffffff1f)
                                            } else {
                                                rgba(0x00000000)
                                            })
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(t.s(12.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(if active {
                                                rgb(0xffffff)
                                            } else {
                                                rgba(0xf5f5f7d9)
                                            })
                                            .cursor_pointer()
                                            .hover(move |s| {
                                                s.bg(if active {
                                                    rgba(0xffffff29)
                                                } else {
                                                    rgba(0xffffff1c)
                                                })
                                                .text_color(rgb(0xffffff))
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if this.player_recovery_open {
                                                    this.close_player_recovery_overlay(cx);
                                                } else {
                                                    this.open_player_recovery_overlay(cx);
                                                }
                                            }))
                                            .child(sources_btn_label),
                                    )
                                })
                                // 3. Altyazı (CC) (non-trailer, key S) + quiet 4px status dot below
                                .when(!is_trailer, |el| {
                                    let active = app.sub_studio_open;
                                    let show_dot = sub_is_active || app.sub_translating;
                                    let dot_color = if app.sub_translating {
                                        t.accent
                                    } else {
                                        rgb(0xffffff)
                                    };
                                    el.child(
                                        cinema_icon_btn(
                                            "cinema-sub-popover-btn",
                                            t.s(36.0),
                                            active,
                                            icon_subtitles(t.s(18.0), rgb(0xf5f5f7)),
                                        )
                                        .relative()
                                        .when(show_dot, |btn| {
                                            btn.child(
                                                div()
                                                    .absolute()
                                                    .bottom(px(3.0))
                                                    .w(px(4.0))
                                                    .h(px(4.0))
                                                    .rounded_full()
                                                    .bg(dot_color),
                                            )
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_sub_studio(cx);
                                        })),
                                    )
                                })
                                // 4. Ayarlar (Unified Layered Settings Gear)
                                .child(
                                    cinema_icon_btn(
                                        "cinema-settings-popover-btn",
                                        t.s(36.0),
                                        settings_open,
                                        icon_settings_gear(t.s(18.0), rgb(0xf5f5f7)),
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        set_sleep_timer_subpage_open(false);
                                        this.toggle_player_settings_popover(cx);
                                    })),
                                )
                                // 5. Tam Ekran (Single fullscreen button, key F)
                                .child(
                                    cinema_icon_btn(
                                        "cinema-dock-fullscreen-btn",
                                        t.s(36.0),
                                        false,
                                        icon_fullscreen(t.s(17.0), rgb(0xf5f5f7), is_fullscreen),
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_cinema_fullscreen(window, cx);
                                    })),
                                ),
                        ),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cinema_timestamp_formats_mm_ss_and_hh_mm_ss() {
        assert_eq!(format_cinema_timestamp(0.0, false), "00:00");
        assert_eq!(format_cinema_timestamp(862.0, true), "00:14:22");
        assert_eq!(format_cinema_timestamp(9974.0, true), "02:46:14");
        assert_eq!(format_cinema_timestamp(65.0, false), "01:05");
    }

    #[test]
    fn friendly_codec_maps_internal_names_cleanly() {
        assert_eq!(friendly_video_codec(Some("hevc")).as_deref(), Some("HEVC"));
        assert_eq!(
            friendly_video_codec(Some("H.265 / HEVC (High Efficiency Video Coding)")).as_deref(),
            Some("HEVC")
        );
        assert_eq!(
            friendly_video_codec(Some("AVFrame to AVPacket passthrough")).as_deref(),
            Some("LIBMPV")
        );
        assert_eq!(
            friendly_video_codec(Some("wrapped_avframe")).as_deref(),
            Some("LIBMPV")
        );
        assert_eq!(
            friendly_audio_codec(Some("ATSC A/52B (AC-3, E-AC-3)")).as_deref(),
            Some("EAC3")
        );
        assert_eq!(friendly_audio_codec(Some("eac3")).as_deref(), Some("EAC3"));
        assert_eq!(resolution_tag(3840, 2160).as_deref(), Some("4K"));
        assert_eq!(resolution_tag(1920, 1080).as_deref(), Some("1080p"));
        assert_eq!(resolution_tag(1280, 720).as_deref(), Some("720p"));
    }

    #[test]
    fn shortcuts_cheat_sheet_covers_all_pro_controls() {
        assert_eq!(CINEMA_SHORTCUT_ROWS.len(), 16);
        let keys: Vec<&str> = CINEMA_SHORTCUT_ROWS
            .iter()
            .flat_map(|&((lk, _), (rk, _))| [lk, rk])
            .collect();
        let descs: Vec<&str> = CINEMA_SHORTCUT_ROWS
            .iter()
            .flat_map(|&((_, ld), (_, rd))| [ld, rd])
            .collect();
        for expected in [
            "Space",
            "Basılı Tut (Fare / Space)",
            "B / Shift+B",
            "Ctrl+Shift+I",
            "E",
            "Q",
            "P",
            "R",
            "Shift+N / Shift+P",
            "T",
            "F",
            "S",
            "G / H",
            "Shift + G",
            "Shift + D",
            "F12 / Ctrl+Shift+S",
            "Shift + F12",
            "PgUp / PgDn",
            "A",
            "V",
            "Z",
            "X",
            "?",
            "Esc",
        ] {
            assert!(
                keys.contains(&expected),
                "Missing expected shortcut keycap: {expected}"
            );
        }
        for expected_desc in [
            "Mini Oynatıcı (PiP)",
            "Ne Dedi? (-10 sn + Altyazı)",
            "En-Boy / Yakınlaştırma (5 mod)",
            "Sonraki / Önceki Bölüm",
            "Sahne İşareti Ekle / Sonraki",
            "Akış Bilgisi",
            "2× Hızlı İleri",
        ] {
            assert!(
                descs.contains(&expected_desc),
                "Missing expected shortcut description: {expected_desc}"
            );
        }
    }

    #[test]
    fn sleep_timer_badge_and_cue_preview_format_cleanly() {
        assert_eq!(format_sleep_timer_badge(SleepTimerMode::Off, None), "Kapalı");
        assert_eq!(
            format_sleep_timer_badge(SleepTimerMode::Minutes(30), Some(14 * 60 + 5)),
            "14:05"
        );
        assert_eq!(
            format_sleep_timer_badge(SleepTimerMode::Minutes(30), None),
            "30 dk"
        );
        assert_eq!(
            format_sleep_timer_badge(SleepTimerMode::EndOfEpisode, Some(95)),
            "Bölüm Sonu · 01:35"
        );
        assert_eq!(
            format_sleep_timer_badge(SleepTimerMode::EndOfEpisode, None),
            "Bölüm Sonu"
        );
        assert_eq!(
            sanitize_cue_preview_line("Line 1 &amp; stuff\n  Line 2  "),
            "Line 1 & stuff · Line 2"
        );
        assert_eq!(sanitize_cue_preview_line("   \n  "), "(Boş satır)");
    }

    #[test]
    fn cinema_player_and_panel_contain_zero_unicode_emojis() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        for rel in ["src/ui/cinema_player.rs", "src/ui/player_panel.rs"] {
            let content = std::fs::read_to_string(root.join(rel))
                .unwrap_or_else(|e| panic!("failed to read {rel}: {e}"));
            for (line_idx, line) in content.lines().enumerate() {
                for ch in line.chars() {
                    let cp = ch as u32;
                    let is_emoji = (0x1F000..=0x1FFFF).contains(&cp)
                        || (0x2600..=0x27BF).contains(&cp)
                        || (0x231A..=0x23FA).contains(&cp)
                        || cp == 0xFE0F;
                    assert!(
                        !is_emoji,
                        "{rel}:{} contains forbidden Unicode emoji U+{cp:04X} ({ch})",
                        line_idx + 1
                    );
                }
            }
        }
    }

    #[test]
    fn settings_audio_summary_and_delay_format_cleanly() {
        assert_eq!(format_audio_delay_label(0.0), "0 ms");
        assert_eq!(format_audio_delay_label(0.050), "+50 ms");
        assert_eq!(format_audio_delay_label(-0.150), "-150 ms");

        assert_eq!(
            format_settings_audio_summary("EN · EAC3".to_string(), false, 0.0),
            "EN · EAC3"
        );
        assert_eq!(
            format_settings_audio_summary("EN · EAC3".to_string(), true, 0.002),
            "EN · EAC3 · Gece"
        );
        assert_eq!(
            format_settings_audio_summary("EN · EAC3".to_string(), false, 0.050),
            "EN · EAC3 · +50ms"
        );
        assert_eq!(
            format_settings_audio_summary("EN · EAC3".to_string(), true, -0.100),
            "EN · EAC3 · Gece · -100ms"
        );
    }

    #[test]
    fn seek_hover_label_includes_active_chapter_title() {
        let chapters = vec![
            MpvChapter {
                title: "Soğuk Açılış".to_string(),
                time: 0.0,
            },
            MpvChapter {
                title: "Sığınak &amp; Düğün".to_string(),
                time: 420.0,
            },
            MpvChapter {
                title: "   ".to_string(),
                time: 900.0,
            },
        ];

        assert_eq!(
            format_seek_hover_label(&[], &[], 3600.0, 125.0, false),
            ("02:05".to_string(), false)
        );
        assert_eq!(
            format_seek_hover_label(&chapters, &[], 3600.0, 430.0, false),
            ("07:10 · Sığınak & Düğün".to_string(), true)
        );
        assert_eq!(
            format_seek_hover_label(&chapters, &[], 3600.0, 950.0, true),
            ("00:15:50".to_string(), false)
        );

        let bookmarks = vec![SceneBookmark {
            id: "bm-1".to_string(),
            season: None,
            episode: None,
            position_sec: 1000.0,
            label: "Çöl &amp; Solucan".to_string(),
            created_at: chrono::Utc::now(),
        }];
        // Within +-1.5% of 2000s (+-30s) -> shows bookmark label over chapter
        assert_eq!(
            format_seek_hover_label(&chapters, &bookmarks, 2000.0, 1020.0, false),
            ("17:00 · Çöl & Solucan".to_string(), true)
        );
        // Outside +-1.5% (1050s -> 50s away > 30s) -> falls back to chapter / bare timestamp
        assert_eq!(
            format_seek_hover_label(&chapters, &bookmarks, 2000.0, 1050.0, false),
            ("17:30".to_string(), false)
        );
    }

    #[test]
    fn telemetry_formatters_render_speeds_bitrates_and_color_cleanly() {
        assert_eq!(format_telemetry_speed_bps(0.0), "0 KB/s");
        assert_eq!(format_telemetry_speed_bps(420_000.0), "420 KB/s");
        assert_eq!(format_telemetry_speed_bps(12_400_000.0), "12.4 MB/s");
        assert_eq!(format_telemetry_bitrate_bps(500.0), None);
        assert_eq!(
            format_telemetry_bitrate_bps(14_200_000.0).as_deref(),
            Some("14.2 Mbps")
        );
        assert_eq!(format_audio_channels_label(6).as_deref(), Some("5.1"));
        assert_eq!(format_audio_channels_label(2).as_deref(), Some("2.0"));
        let lt = LivePlaybackTelemetry {
            video_primaries: "bt.2020".to_string(),
            video_gamma: "pq".to_string(),
            ..Default::default()
        };
        assert_eq!(format_telemetry_color_space(&lt), "bt.2020 / pq");
        assert_eq!(
            format_telemetry_color_space(&LivePlaybackTelemetry::default()),
            "\u{2014}"
        );
    }

    #[test]
    fn ranked_stream_row_formats_headline_and_metadata_cleanly() {
        use crate::api::stremio::RawAddonStream;
        use crate::core::stream_ranker::{ScoreBreakdown, ScoreTier, SourceType, StreamMetadata};

        let ranked = RankedStream {
            index: 0,
            stream: RawAddonStream {
                addon_id: "torrentio".to_string(),
                addon_name: "Torrentio".to_string(),
                name: "4K HDR".to_string(),
                title: "Fallout.S01E01.2160p".to_string(),
                description: String::new(),
                url: None,
                external_url: None,
                info_hash: Some("deadbeef".to_string()),
                file_idx: Some(0),
                sources: Vec::new(),
                filename: None,
                binge_group: None,
                video_size: None,
                request_headers: Default::default(),
                is_external_hint: false,
            },
            meta: StreamMetadata {
                addon_name: "Torrentio".to_string(),
                release_title: "Fallout.S01E01.2160p".to_string(),
                resolution: Resolution::Uhd4k,
                is_hdr: true,
                codec: Some("HEVC".to_string()),
                audio_label: Some("5.1".to_string()),
                source: SourceType::WebDl,
                seeders: Some(342),
                size_label: Some("18.4 GB".to_string()),
                ..Default::default()
            },
            score: 96,
            tier: ScoreTier::High,
            reasons: Vec::new(),
            breakdown: ScoreBreakdown::default(),
        };

        let (headline, subtitle) = format_ranked_stream_row(&ranked);
        assert_eq!(headline, "4K · HDR · HEVC · 5.1");
        assert_eq!(subtitle, "342 seed · 18.4 GB · Torrentio");

        let mut jet_ranked = ranked.clone();
        jet_ranked.meta.speed_tier = SpeedTier::Jet;
        let (j_head, j_speed, j_tail) = format_ranked_stream_row_parts(&jet_ranked);
        assert_eq!(j_head, "4K · HDR · HEVC · 5.1");
        assert_eq!(j_speed.as_deref(), Some("Jet · 342 seed"));
        assert_eq!(j_tail, "18.4 GB · Torrentio");

        let mut http_ranked = ranked;
        http_ranked.meta.seeders = None;
        http_ranked.meta.size_label = None;
        http_ranked.meta.addon_name = "WebStreamr".to_string();
        http_ranked.meta.speed_tier = SpeedTier::InstantHttp;
        let (_, h_speed, h_tail) = format_ranked_stream_row_parts(&http_ranked);
        assert_eq!(h_speed.as_deref(), Some("Anında HTTP"));
        assert_eq!(h_tail, "WebStreamr");
    }

    #[test]
    fn connecting_telemetry_formats_quality_speed_and_attempt() {
        use crate::api::stremio::RawAddonStream;
        use crate::core::stream_ranker::{ScoreBreakdown, ScoreTier, SourceType, StreamMetadata};

        let jet_stream = RankedStream {
            index: 0,
            stream: RawAddonStream {
                addon_id: "torrentio".to_string(),
                addon_name: "Torrentio".to_string(),
                name: "1080p".to_string(),
                title: "Movie.1080p".to_string(),
                description: String::new(),
                url: None,
                external_url: None,
                info_hash: Some("abcdef".to_string()),
                file_idx: Some(0),
                sources: Vec::new(),
                filename: None,
                binge_group: None,
                video_size: None,
                request_headers: Default::default(),
                is_external_hint: false,
            },
            meta: StreamMetadata {
                addon_name: "Torrentio".to_string(),
                release_title: "Movie.1080p".to_string(),
                resolution: Resolution::Fhd1080,
                speed_tier: SpeedTier::Jet,
                seeders: Some(532),
                size_label: Some("3.8 GB".to_string()),
                source: SourceType::WebDl,
                ..Default::default()
            },
            score: 92,
            tier: ScoreTier::High,
            reasons: Vec::new(),
            breakdown: ScoreBreakdown::default(),
        };

        let (line, ratio) = format_connecting_telemetry_parts(
            Some(&jet_stream),
            true,
            false,
            0,
            5,
            None,
            false,
            0,
            false,
            false,
            None,
        );
        assert_eq!(line, "1080p · Jet · 532 seed · Bağlanıyor (1/5)");
        assert!((ratio - 0.20).abs() < 0.01);

        let (q, chip, summary) = format_recovery_stream_row_parts(&jet_stream);
        assert_eq!(q, "1080p");
        assert_eq!(chip, Some("Jet"));
        assert_eq!(summary, "532 seed · 3.8 GB · Torrentio");
    }

    #[test]
    fn visible_subtitle_candidates_caps_12_tr_and_6_en_sorted() {
        use crate::core::subtitles::MatchTier;

        let mut cands = Vec::new();
        for i in 0..16 {
            cands.push(SubtitleCandidate {
                id: format!("tr-{i}"),
                url: format!("https://subs.example/tr-{i}.srt"),
                lang: "Turkish".to_string(),
                lang_code: "tr".to_string(),
                label: format!("TR #{i}"),
                source: "OpenSubtitles v3".to_string(),
                movie_release_name: None,
                subtitle_file_name: None,
                release_group: None,
                encoding: None,
                downloads: i as u32 * 10,
                hearing_impaired: false,
                season: None,
                episode: None,
                match_score: (70 + i as u8).min(99),
                match_tier: MatchTier::High,
                match_reasons: Vec::new(),
                is_forced: i == 15,
                is_sdh: false,
            });
        }
        for i in 0..9 {
            cands.push(SubtitleCandidate {
                id: format!("en-{i}"),
                url: format!("https://subs.example/en-{i}.srt"),
                lang: "English".to_string(),
                lang_code: "en".to_string(),
                label: format!("EN #{i}"),
                source: "YIFYSubtitles".to_string(),
                movie_release_name: None,
                subtitle_file_name: None,
                release_group: None,
                encoding: None,
                downloads: i as u32 * 5,
                hearing_impaired: false,
                season: None,
                episode: None,
                match_score: (80 + i as u8).min(99),
                match_tier: MatchTier::High,
                match_reasons: Vec::new(),
                is_forced: false,
                is_sdh: false,
            });
        }

        let selected = select_visible_subtitle_candidates(&cands);
        assert_eq!(selected.len(), 18);
        let tr_count = selected.iter().filter(|(_, c)| c.lang_code == "tr").count();
        let en_count = selected.iter().filter(|(_, c)| c.lang_code == "en").count();
        assert_eq!(tr_count, 12);
        assert_eq!(en_count, 6);
        // Non-forced highest score TR candidate (index 14, score 84) must come before forced (index 15, score 85)
        assert_eq!(selected[0].0, 14);
        assert_eq!(selected[12].0, 24);
    }

    #[test]
    fn sub_delay_inline_label_formats_cleanly() {
        assert_eq!(format_sub_delay_inline_label(0.0), "Sıfırla (0.0s)");
        assert_eq!(format_sub_delay_inline_label(0.1), "Sıfırla (+0.1s)");
        assert_eq!(format_sub_delay_inline_label(-0.5), "Sıfırla (-0.5s)");
        assert_eq!(format_sub_delay_inline_label(0.25), "Sıfırla (+0.25s)");
    }

    #[test]
    fn player_bootstrap_overlay_gates_running_failed_pip_and_connecting_strip() {
        let running_blocking = FirstRunBootstrapState::Running {
            active: RuntimeComponent::StreamingServer,
            completed_steps: 0,
            total_steps: 1,
            percent: 64,
            label: "P2P akış sunucusu indiriliyor...".to_string(),
            blocks_playback: true,
        };
        assert_eq!(
            resolve_player_bootstrap_overlay(&running_blocking, false, false, false, true),
            Some(PlayerBootstrapOverlayState::Running {
                active: RuntimeComponent::StreamingServer,
                percent: 64,
                label: "P2P akış sunucusu indiriliyor...".to_string(),
            })
        );
        // Hidden cleanly in PiP mode and while recovery overlay is open
        assert_eq!(
            resolve_player_bootstrap_overlay(&running_blocking, true, false, false, true),
            None
        );
        assert_eq!(
            resolve_player_bootstrap_overlay(&running_blocking, false, false, true, true),
            None
        );

        // Silent background bootstrap (blocks_playback: false) never shows the cinema card
        let running_silent = FirstRunBootstrapState::Running {
            active: RuntimeComponent::Ffmpeg,
            completed_steps: 0,
            total_steps: 1,
            percent: 30,
            label: "FFmpeg indiriliyor...".to_string(),
            blocks_playback: false,
        };
        assert_eq!(
            resolve_player_bootstrap_overlay(&running_silent, false, false, false, false),
            None
        );

        // Clamped percent and fallback status label when empty
        let running_empty_label = FirstRunBootstrapState::Running {
            active: RuntimeComponent::Libmpv,
            completed_steps: 0,
            total_steps: 1,
            percent: 120,
            label: "   ".to_string(),
            blocks_playback: true,
        };
        assert_eq!(
            resolve_player_bootstrap_overlay(&running_empty_label, false, false, false, true),
            Some(PlayerBootstrapOverlayState::Running {
                active: RuntimeComponent::Libmpv,
                percent: 100,
                label: "Video Motoru (libmpv) hazırlanıyor...".to_string(),
            })
        );
        assert!((bootstrap_progress_ratio(0) - 0.0).abs() < f32::EPSILON);
        assert!((bootstrap_progress_ratio(64) - 0.64).abs() < 0.001);
        assert!((bootstrap_progress_ratio(150) - 1.0).abs() < f32::EPSILON);

        // Failed state shows ONLY when !pip && !first_frame_ready && !player_recovery_open && pending playback exists
        let failed = FirstRunBootstrapState::Failed {
            component: RuntimeComponent::StreamingServer,
            message: "Bağlantı zaman aşımına uğradı".to_string(),
        };
        assert_eq!(
            resolve_player_bootstrap_overlay(&failed, false, false, false, true),
            Some(PlayerBootstrapOverlayState::Failed {
                component: RuntimeComponent::StreamingServer,
                message: "Bağlantı zaman aşımına uğradı".to_string(),
            })
        );
        assert_eq!(
            resolve_player_bootstrap_overlay(&failed, true, false, false, true),
            None
        );
        assert_eq!(
            resolve_player_bootstrap_overlay(&failed, false, true, false, true),
            None
        );
        assert_eq!(
            resolve_player_bootstrap_overlay(&failed, false, false, true, true),
            None
        );
        assert_eq!(
            resolve_player_bootstrap_overlay(&failed, false, false, false, false),
            None
        );

        // Idle / Probing / Ready never render the bootstrap card
        for inactive in [
            FirstRunBootstrapState::Idle,
            FirstRunBootstrapState::Probing,
            FirstRunBootstrapState::Ready,
        ] {
            assert_eq!(
                resolve_player_bootstrap_overlay(&inactive, false, false, false, true),
                None
            );
        }

        // Connecting Strip is strictly suppressed whenever the bootstrap card is active
        assert!(should_show_connecting_strip(
            false, false, false, false, false, false
        ));
        assert!(!should_show_connecting_strip(
            false, false, false, false, false, true
        ));
    }
}
