use gpui::{
    div, img, linear_color_stop, linear_gradient, prelude::*, px, rgb, rgba, AnyElement, Context,
    FontWeight, HoverListenerMode, MouseButton, ObjectFit,
};

use crate::api::stremio::{
    metahub_background_url, metahub_poster_url, parse_meta_imdb, MetaSummary,
};
use crate::app::AetherApp;
use crate::ui::reviews::{render_reviews_header, render_reviews_list};
use crate::ui::theme::ThemeTokens;
use crate::ui::{
    format_runtime_tr, icon_check, icon_chevron, icon_close, icon_eye_off, icon_fullscreen_mini,
    icon_plus, icon_speaker_mini, localize_genre_tr, sanitize_synopsis_source, truncate_words,
};

/// Formats a concise Hover Stage synopsis up to `max_chars`, preferring a clean sentence boundary
/// (`.`, `!`, `?`) so multi-sentence Turkish synopses finish naturally without mid-verb cuts.
fn format_hover_synopsis(text: &str, max_chars: usize) -> String {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.chars().count() <= max_chars {
        return normalized;
    }
    let slice: String = normalized.chars().take(max_chars).collect();
    let min_sentence_chars = (max_chars * 55) / 100;
    let mut best_end_byte: Option<usize> = None;
    let chars: Vec<(usize, char)> = slice.char_indices().collect();
    for (idx, &(byte_idx, ch)) in chars.iter().enumerate() {
        if idx + 1 < min_sentence_chars {
            continue;
        }
        if matches!(ch, '.' | '!' | '?') {
            // Skip mid-ellipsis dots ("...") and decimal numbers ("8.5")
            let prev_is_dot = idx > 0 && chars[idx - 1].1 == '.';
            let next_is_dot = idx + 1 < chars.len() && chars[idx + 1].1 == '.';
            let next_is_digit = idx + 1 < chars.len() && chars[idx + 1].1.is_ascii_digit();
            if !prev_is_dot && !next_is_dot && !next_is_digit {
                best_end_byte = Some(byte_idx + ch.len_utf8());
            }
        }
    }
    if let Some(end_byte) = best_end_byte {
        slice[..end_byte].trim_end().to_string()
    } else {
        truncate_words(&normalized, max_chars)
    }
}

/// Renders the sleek BIG 16:9 Cinema Hover Trailer Stage (responsive `780..860px` wide,
/// `max_h = (vp_h - 80).clamp(580, 820)`) centered cleanly over browse routes with smooth
/// `160ms` cubic ease-out fade-in (`app.hover_stage_opacity`).
/// - Plays the real trailer LIVE inside the top 16:9 stage (skipping initial black frames)
/// - Displays pre-warmed Turkish synopsis + quiet Orijinal/TR toggle + Detail-First `Sayfaya Git` CTA
/// - Shows live Turkish-translated `İzleyici Yorumları` DIRECTLY INSIDE the Hover Stage with
///   120fps smooth scrolling so the card stays spacious and never overflows on 1440px or 2560px!
pub fn render_hover_trailer_stage(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> Option<AnyElement> {
    let summary = app.hover_stage_summary.as_ref()?;
    let detail = app.hover_stage_detail.as_ref();

    let vp_w = app.viewport_width_px.max(960.0);
    let vp_h = app.viewport_height_px.max(660.0);
    let stage_w_px = (vp_w * 0.43).clamp(780.0, 860.0);
    let max_stage_h_px = (vp_h - 80.0).clamp(580.0, 820.0);
    let video_h_px = (stage_w_px * 0.455).clamp(340.0, 400.0).min(max_stage_h_px * 0.48);
    let reviews_max_h_px = (max_stage_h_px - video_h_px - 205.0).clamp(150.0, 240.0);
    let stage_opacity = app.hover_stage_opacity.clamp(0.0, 1.0);

    let id = detail
        .map(|d| d.id.clone())
        .unwrap_or_else(|| summary.id.clone());
    let media_type = detail
        .map(|d| d.media_type.clone())
        .unwrap_or_else(|| summary.media_type.clone());
    let title = detail
        .map(|d| d.name.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| summary.name.clone());

    let bg_url = detail
        .and_then(|d| d.background.clone())
        .or_else(|| summary.background.clone())
        .or_else(|| metahub_background_url(&id))
        .or_else(|| detail.and_then(|d| d.poster.clone()))
        .or_else(|| summary.poster.clone())
        .or_else(|| metahub_poster_url(&id));

    let year_opt = detail
        .and_then(|d| d.release_info.clone().or_else(|| d.year.clone()))
        .or_else(|| summary.release_info.clone());
    let runtime_opt = detail
        .and_then(|d| d.runtime.clone())
        .or_else(|| summary.runtime.clone());
    let imdb_opt = detail
        .and_then(|d| d.imdb_rating.clone())
        .or_else(|| summary.imdb_rating.clone());
    let genres: Vec<String> = detail
        .map(|d| d.genres.clone())
        .filter(|g| !g.is_empty())
        .unwrap_or_else(|| summary.genres.clone());

    let mut facts = Vec::new();
    if let Some(ref y) = year_opt {
        let trimmed = y.trim();
        if !trimmed.is_empty() {
            facts.push(trimmed.to_string());
        }
    }
    if let Some(ref rt) = runtime_opt {
        let formatted = format_runtime_tr(rt);
        if !formatted.is_empty() {
            facts.push(formatted);
        }
    }
    if let Some(ref rating) = imdb_opt {
        let trimmed = rating.trim();
        if !trimmed.is_empty() && parse_meta_imdb(Some(trimmed)).is_some() {
            facts.push(format!("IMDb {trimmed}"));
        }
    }
    for g in genres.iter().take(2) {
        facts.push(localize_genre_tr(g).to_string());
    }
    let facts_line = if facts.is_empty() {
        if media_type.eq_ignore_ascii_case("series") {
            "Dizi".to_string()
        } else {
            "Film".to_string()
        }
    } else {
        facts.join(" · ")
    };

    let raw_desc = detail
        .and_then(|d| d.description.as_deref())
        .or(summary.description.as_deref())
        .map(sanitize_synopsis_source)
        .filter(|s| !s.is_empty());
    let has_tr_synopsis = raw_desc
        .as_deref()
        .map(|s| app.has_turkish_translation(s))
        .unwrap_or(false);
    let synopsis_display = raw_desc
        .as_deref()
        .map(|s| format_hover_synopsis(&app.display_text_tr(s), 265));

    let stage_key = format!("stage:{id}");
    let live_frame = app.active_preview_frame_for(&stage_key).cloned();
    let has_live_video = live_frame.is_some();
    let preview_progress = app.preview_progress_ratio_for(&stage_key);
    let is_loading = app.is_preview_loading_for(&stage_key);
    let is_muted = app.is_preview_muted();
    let trailer_error = if app.active_preview_key.as_deref() == Some(stage_key.as_str()) {
        app.preview_trailer_state.error.clone()
    } else {
        None
    };
    let source_label = if app.active_preview_key.as_deref() == Some(stage_key.as_str()) {
        app.active_preview_source_label.clone()
    } else {
        None
    };

    let in_library = app.is_in_library(&id);
    let summary_for_list: MetaSummary = detail
        .map(|d| d.to_summary())
        .unwrap_or_else(|| summary.clone());

    let detail_mt = media_type.clone();
    let detail_id = id.clone();
    let fs_mt = media_type.clone();
    let fs_id = id.clone();
    let fs_title = title.clone();
    let fs_yt = detail.and_then(|d| d.trailer_yt_id.clone());
    let prev_mt = media_type.clone();
    let prev_id = id.clone();
    let dismiss_id = id.clone();
    let dismiss_title = title.clone();

    let reviews_header = render_reviews_header(app, &id, true, 3, t);
    let reviews_body = render_reviews_list(app, &id, 3, true, "hover-rev", t, cx);
    let reviews_has_overflow = app.hover_reviews_scroll.max_offset().y > px(2.0);

    let sheet_bg = t.bg_sheet;
    let fallback_bg = t.bg_elevated;
    let cta_hover = t.cta_bg_hover;
    let glass_hover = t.bg_surface_hover;
    let control_hover = t.bg_control_hover;
    let border_strong = t.border_strong;
    let text_primary = t.text_primary;

    Some(
        div()
            .id("hover-stage-backdrop")
            .absolute()
            .inset_0()
            .bg(rgba(0x00000084))
            .opacity(stage_opacity)
            .flex()
            .items_center()
            .justify_center()
            .p(t.s(20.0))
            .on_scroll(cx.listener(|this, _, _, cx| {
                this.dismiss_hover_stage_if_unpinned(cx);
            }))
            .on_click(cx.listener(|this, _, _, cx| {
                this.close_hover_stage(cx);
            }))
            // Big 16:9 Cinema Hover Trailer Stage Card (responsive `780..860px` wide)
            .child(
                div()
                    .id("hover-stage-card")
                    .w(px(stage_w_px.round()))
                    .max_w(gpui::relative(0.92))
                    .max_h(px(max_stage_h_px.round()))
                    .rounded(px(16.0))
                    .bg(sheet_bg)
                    .border_1()
                    .border_color(t.border_strong)
                    .shadow(t.modal_shadow())
                    .overflow_hidden()
                    .occlude()
                    .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
                    .flex()
                    .flex_col()
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        this.on_hover_stage_card_hover(*hovered, cx);
                    }))
                    .on_scroll(cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| {
                            cx.stop_propagation();
                        }),
                    )
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }))
                    // 1. Top 16:9 Live Trailer Video Stage (responsive 16:9 height)
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(video_h_px.round()))
                            .flex_shrink_0()
                            .bg(rgb(0x050507))
                            .overflow_hidden()
                            // Layer 0: Crisp cinema backdrop while trailer buffers / black intro skipped
                            .when_some(bg_url, |el, url| {
                                el.child(
                                    div().absolute().inset_0().child(
                                        img(url)
                                            .size_full()
                                            .object_fit(ObjectFit::Cover)
                                            .with_loading(move || {
                                                div()
                                                    .size_full()
                                                    .bg(fallback_bg)
                                                    .into_any_element()
                                            })
                                            .with_fallback(move || {
                                                div()
                                                    .size_full()
                                                    .bg(fallback_bg)
                                                    .into_any_element()
                                            }),
                                    ),
                                )
                            })
                            // Layer 1: LIVE decoded non-black trailer video frames (`848x480` BGRA)
                            .when_some(live_frame, |el, frame| {
                                el.child(
                                    div().absolute().inset_0().child(
                                        img(frame.image)
                                            .size_full()
                                            .object_fit(ObjectFit::Cover),
                                    ),
                                )
                            })
                            // Layer 2a: Top vignette for status capsule & top-right controls
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .right_0()
                                    .h(px(70.0))
                                    .bg(linear_gradient(
                                        180.0,
                                        linear_color_stop(rgba(0x00000099), 0.0),
                                        linear_color_stop(rgba(0x00000000), 1.0),
                                    )),
                            )
                            // Layer 2b: Smooth bottom cinema scrim blending into dark editorial body
                            .child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .right_0()
                                    .bottom_0()
                                    .h(t.s(164.0))
                                    .bg(linear_gradient(
                                        180.0,
                                        linear_color_stop(sheet_bg.alpha(0.0), 0.0),
                                        linear_color_stop(sheet_bg, 0.98),
                                    )),
                            )
                            // Top-left live trailer status capsule
                            .child(
                                div()
                                    .absolute()
                                    .top(t.s(14.0))
                                    .left(t.s(18.0))
                                    .px(t.s(10.0))
                                    .py(px(5.0))
                                    .rounded(t.pill_radius())
                                    .bg(rgba(0x09090cc8))
                                    .border_1()
                                    .border_color(rgba(0xffffff24))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(7.0))
                                    .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(
                                        if has_live_video {
                                            t.accent
                                        } else if trailer_error.is_some() {
                                            t.text_muted
                                        } else {
                                            t.status_warn
                                        },
                                    ))
                                    .child(
                                        div()
                                            .text_size(t.s(11.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(0xf5f5f7))
                                            .child(if has_live_video {
                                                match source_label {
                                                    Some(lbl) => format!("CANLI FRAGMAN · {lbl}"),
                                                    None => "CANLI FRAGMAN".to_string(),
                                                }
                                            } else if is_loading {
                                                "Fragman yükleniyor...".to_string()
                                            } else if trailer_error.is_some() {
                                                "Fragman bulunamadı".to_string()
                                            } else {
                                                "FRAGMAN ÖNİZLEME".to_string()
                                            }),
                                    ),
                            )
                            // Top-right Mute/Unmute + Close circular frosted buttons
                            .child(
                                div()
                                    .absolute()
                                    .top(t.s(12.0))
                                    .right(t.s(16.0))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(t.s(8.0))
                                    .child(
                                        div()
                                            .id("hover-stage-mute-btn")
                                            .h(t.s(32.0))
                                            .px(t.s(12.0))
                                            .rounded_full()
                                            .bg(rgba(0x09090cd4))
                                            .border_1()
                                            .border_color(rgba(0xffffff28))
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(glass_hover))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_preview_trailer_mute(cx);
                                            }))
                                            .child(icon_speaker_mini(
                                                t.s(13.5),
                                                rgb(0xf5f5f7),
                                                is_muted,
                                            ))
                                            .child(
                                                div()
                                                    .text_size(t.s(11.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(rgb(0xf5f5f7))
                                                    .child(if is_muted {
                                                        "Ses Aç"
                                                    } else {
                                                        "Sesi Kapat"
                                                    }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("hover-stage-close-btn")
                                            .w(t.s(32.0))
                                            .h(t.s(32.0))
                                            .rounded_full()
                                            .bg(rgba(0x09090cd4))
                                            .border_1()
                                            .border_color(rgba(0xffffff28))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(glass_hover))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.close_hover_stage(cx);
                                            }))
                                            .child(icon_close(t.s(12.0), rgb(0xf5f5f7))),
                                    ),
                            )
                            // Bottom-left Title & Localized Facts Line over Cinema Scrim
                            .child(
                                div()
                                    .absolute()
                                    .left(t.s(22.0))
                                    .right(t.s(22.0))
                                    .bottom(t.s(12.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .text_size(t.s(25.0))
                                            .line_height(t.s(29.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(t.text_primary)
                                            .truncate()
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .text_size(t.s(12.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.text_secondary)
                                            .truncate()
                                            .child(facts_line),
                                    ),
                            )
                            // Whisper-thin 2px live playback progress hairline along bottom of 16:9 stage
                            .when_some(preview_progress, |el, ratio| {
                                el.child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .right_0()
                                        .bottom_0()
                                        .h(px(2.0))
                                        .bg(rgba(0xffffff1e))
                                        .child(
                                            div()
                                                .h_full()
                                                .w(gpui::relative(ratio))
                                                .bg(t.accent),
                                        ),
                                )
                            }),
                    )
                    // 2. Concise Turkish Synopsis + Clean Detail-First Action Row
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(t.s(22.0))
                            .pt(t.s(8.0))
                            .pb(t.s(14.0))
                            .flex()
                            .flex_col()
                            .gap(t.s(11.0))
                            .when_some(synopsis_display, |el, plot| {
                                el.child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_start()
                                        .justify_between()
                                        .gap(t.s(12.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_size(t.s(12.5))
                                                .line_height(t.s(18.5))
                                                .text_color(t.text_secondary)
                                                .child(plot),
                                        )
                                        .when(has_tr_synopsis, |sel| {
                                            sel.child(
                                                div()
                                                    .id("hover-stage-lang-toggle")
                                                    .flex_shrink_0()
                                                    .px(px(6.0))
                                                    .py(px(2.0))
                                                    .rounded(px(5.0))
                                                    .text_size(t.s(10.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(t.text_muted)
                                                    .cursor_pointer()
                                                    .hover(move |s| {
                                                        s.bg(control_hover)
                                                            .text_color(text_primary)
                                                    })
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.toggle_show_original_text(cx);
                                                    }))
                                                    .child(if app.show_original_text {
                                                        "TR"
                                                    } else {
                                                        "Orijinal"
                                                    }),
                                            )
                                        }),
                                )
                            })
                            // Crisp Action Bar (Detail-First: NEVER auto-plays!)
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(t.s(10.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(t.s(8.0))
                                            // Pure-white Primary CTA: Sayfaya Git (opens full Detail page!)
                                            .child(
                                                div()
                                                    .id("hover-stage-detail-cta")
                                                    .h(t.s(36.0))
                                                    .px(t.s(18.0))
                                                    .rounded(t.pill_radius())
                                                    .bg(t.cta_bg)
                                                    .text_color(t.cta_text)
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(t.s(6.0))
                                                    .text_size(t.s(13.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .cursor_pointer()
                                                    .hover(move |s| s.bg(cta_hover))
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.close_hover_stage(cx);
                                                            this.open_detail(
                                                                detail_mt.clone(),
                                                                detail_id.clone(),
                                                                cx,
                                                            );
                                                        },
                                                    ))
                                                    .child("Sayfaya Git")
                                                    .child(icon_chevron(
                                                        t.s(11.5),
                                                        t.cta_text,
                                                        true,
                                                    )),
                                            )
                                            // Frosted CTA: Tam Ekran Fragman (seamless handoff at live time_pos!)
                                            .child(
                                                div()
                                                    .id("hover-stage-fullscreen-cta")
                                                    .h(t.s(36.0))
                                                    .px(t.s(15.0))
                                                    .rounded(t.pill_radius())
                                                    .bg(t.bg_glass)
                                                    .border_1()
                                                    .border_color(t.border_strong)
                                                    .text_color(t.text_primary)
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(t.s(7.0))
                                                    .text_size(t.s(12.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .cursor_pointer()
                                                    .hover(move |s| s.bg(glass_hover))
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.handoff_preview_trailer_to_fullscreen(
                                                                fs_mt.clone(),
                                                                fs_id.clone(),
                                                                fs_title.clone(),
                                                                fs_yt.clone(),
                                                                Some(window),
                                                                cx,
                                                            );
                                                        },
                                                    ))
                                                    .child(icon_fullscreen_mini(
                                                        t.s(13.0),
                                                        t.text_primary,
                                                    ))
                                                    .child("Tam Ekran Fragman"),
                                            )
                                            // Frosted CTA: Önizleme (opens Quick-Preview Sheet)
                                            .child(
                                                div()
                                                    .id("hover-stage-preview-cta")
                                                    .h(t.s(36.0))
                                                    .px(t.s(14.0))
                                                    .rounded(t.pill_radius())
                                                    .bg(t.bg_control)
                                                    .border_1()
                                                    .border_color(t.border_subtle)
                                                    .text_color(t.text_primary)
                                                    .flex()
                                                    .items_center()
                                                    .text_size(t.s(12.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .cursor_pointer()
                                                    .hover(move |s| s.bg(control_hover))
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.close_hover_stage(cx);
                                                            this.open_quick_preview(
                                                                prev_mt.clone(),
                                                                prev_id.clone(),
                                                                cx,
                                                            );
                                                        },
                                                    ))
                                                    .child("Önizleme"),
                                            ),
                                    )
                                    // Right-aligned quiet Watchlist toggle (`+ Listem` / `Listede`) + restrained `Önerme` micro-button
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(t.s(8.0))
                                            .child(
                                                div()
                                                    .id("hover-stage-watchlist-cta")
                                                    .h(t.s(36.0))
                                                    .px(t.s(14.0))
                                                    .rounded(t.pill_radius())
                                                    .bg(if in_library {
                                                        t.bg_surface
                                                    } else {
                                                        t.bg_control
                                                    })
                                                    .border_1()
                                                    .border_color(if in_library {
                                                        t.border_strong
                                                    } else {
                                                        t.border_subtle
                                                    })
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(6.0))
                                                    .text_size(t.s(12.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(t.text_primary)
                                                    .cursor_pointer()
                                                    .hover(move |s| s.bg(control_hover))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.toggle_summary_in_library(
                                                            &summary_for_list,
                                                            cx,
                                                        );
                                                    }))
                                                    .child(if in_library {
                                                        icon_check(t.s(13.0), t.status_ok)
                                                    } else {
                                                        icon_plus(t.s(12.5), t.text_primary)
                                                    })
                                                    .child(if in_library {
                                                        "Listede"
                                                    } else {
                                                        "Listem"
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .id("hover-stage-dismiss-cta")
                                                    .h(t.s(36.0))
                                                    .px(t.s(12.0))
                                                    .rounded(t.pill_radius())
                                                    .bg(rgba(0xffffff08))
                                                    .border_1()
                                                    .border_color(t.border_subtle)
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(6.0))
                                                    .text_size(t.s(12.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(t.text_secondary)
                                                    .cursor_pointer()
                                                    .hover(move |s| {
                                                        s.bg(control_hover)
                                                            .border_color(border_strong)
                                                            .text_color(text_primary)
                                                    })
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.dismiss_recommendation(
                                                            &dismiss_id,
                                                            &dismiss_title,
                                                            cx,
                                                        );
                                                        this.close_hover_stage(cx);
                                                    }))
                                                    .child(icon_eye_off(
                                                        t.s(13.0),
                                                        t.text_secondary,
                                                    ))
                                                    .child("Önerme"),
                                            ),
                                    ),
                            ),
                    )
                    // 3. Live Turkish `İzleyici Yorumları` Section RIGHT INSIDE THE HOVER STAGE!
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .border_t_1()
                            .border_color(t.border_hairline)
                            .flex()
                            .flex_col()
                            // Pinned clean header (`İzleyici Yorumları` + translating status + IMDb score)
                            .when_some(reviews_header, |sec, hdr| {
                                sec.child(
                                    div()
                                        .flex_shrink_0()
                                        .px(t.s(22.0))
                                        .pt(t.s(12.0))
                                        .pb(t.s(4.0))
                                        .child(hdr),
                                )
                            })
                            // Smooth-scrollable compact reviews viewport (`max_h(215px)`, zero viewport overflow)
                            .child(
                                div()
                                    .relative()
                                    .w_full()
                                    .flex_1()
                                    .min_h_0()
                                    .child(
                                        div()
                                            .id("hover-stage-reviews-scroll")
                                            .w_full()
                                            .max_h(px(reviews_max_h_px.round()))
                                            .overflow_hidden()
                                            .track_scroll(app.hover_reviews_scroll.handle())
                                            .on_scroll(cx.listener(|this, ev, _, cx| {
                                                if this.hover_reviews_scroll.on_vertical_wheel(ev) {
                                                    this.note_scroll_activity();
                                                    cx.notify();
                                                }
                                                cx.stop_propagation();
                                            }))
                                            .child(
                                                div()
                                                    .w_full()
                                                    .flex_shrink_0()
                                                    .px(t.s(22.0))
                                                    .pb(t.s(14.0))
                                                    .flex()
                                                    .flex_col()
                                                    .child(reviews_body),
                                            ),
                                    )
                                    .when(reviews_has_overflow, |el| {
                                        el.child(
                                            div()
                                                .absolute()
                                                .left_0()
                                                .right_0()
                                                .bottom_0()
                                                .h(px(16.0))
                                                .bg(linear_gradient(
                                                    180.0,
                                                    linear_color_stop(sheet_bg.alpha(0.0), 0.0),
                                                    linear_color_stop(sheet_bg, 1.0),
                                                )),
                                        )
                                    }),
                            ),
                    ),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::format_hover_synopsis;

    #[test]
    fn hover_synopsis_finishes_cleanly_at_sentence_boundary_within_265_chars() {
        let tr = "Paul Atreides, ailesini yok eden komploculardan intikam almak için Chani ve Fremenlerle birleşir. Hayatının aşkı ile bilinen evrenin kaderi arasında bir seçimle yüzleşirken yalnızca kendisinin öngörebileceği korkunç bir geleceği engellemeye çalışır. Üçüncü uzun cümle devam eder.";
        let out = format_hover_synopsis(tr, 265);
        assert!(out.ends_with("engellemeye çalışır."), "got: {out}");
        assert!(out.chars().count() <= 265);
    }
}
