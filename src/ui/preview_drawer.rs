use gpui::{
    div, img, linear_color_stop, linear_gradient, prelude::*, px, rgb, rgba, AnyElement, Context,
    FontWeight, MouseButton, ObjectFit, SharedString,
};

use crate::api::stremio::{
    metahub_background_url, metahub_poster_url, parse_meta_imdb, MetaSummary,
};
use crate::app::{AetherApp, PreviewTab};
use crate::ui::reviews::render_reviews_section_scoped;
use crate::ui::theme::ThemeTokens;
use crate::ui::{
    format_runtime_tr, icon_check, icon_chevron, icon_close, icon_film_reel, icon_fullscreen_mini,
    icon_play_solid, icon_plus, icon_shuffle, icon_speaker_mini, localize_genre_tr,
    render_text_tab, sanitize_synopsis_source, truncate_words,
};

/// Renders the Apple TV+ x Stremio x Arctic Fuse 2 Quick-Preview Cinema Sheet as a sleek
/// right-anchored floating dark frosted overlay above browse routes WITHOUT losing scroll position.
pub fn render_preview_drawer(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> Option<AnyElement> {
    if app.preview_meta.is_none() && app.preview_summary.is_none() && !app.preview_loading {
        return None;
    }

    let detail = app.preview_meta.as_ref();
    let summary = app.preview_summary.as_ref();

    let id = detail
        .map(|d| d.id.clone())
        .or_else(|| summary.map(|s| s.id.clone()))
        .unwrap_or_default();
    let media_type = detail
        .map(|d| d.media_type.clone())
        .or_else(|| summary.map(|s| s.media_type.clone()))
        .unwrap_or_else(|| "movie".to_string());
    let title = detail
        .map(|d| d.name.clone())
        .or_else(|| summary.map(|s| s.name.clone()))
        .unwrap_or_else(|| "Yükleniyor...".to_string());
    let is_series = media_type.eq_ignore_ascii_case("series");

    let bg_url = detail
        .and_then(|d| d.background.clone())
        .or_else(|| summary.and_then(|s| s.background.clone()))
        .or_else(|| metahub_background_url(&id))
        .or_else(|| detail.and_then(|d| d.poster.clone()))
        .or_else(|| summary.and_then(|s| s.poster.clone()))
        .or_else(|| metahub_poster_url(&id));

    let year_opt = detail
        .and_then(|d| d.release_info.clone().or_else(|| d.year.clone()))
        .or_else(|| summary.and_then(|s| s.release_info.clone()));
    let runtime_opt = detail
        .and_then(|d| d.runtime.clone())
        .or_else(|| summary.and_then(|s| s.runtime.clone()));
    let imdb_opt = detail
        .and_then(|d| d.imdb_rating.clone())
        .or_else(|| summary.and_then(|s| s.imdb_rating.clone()));
    let genres: Vec<String> = detail
        .map(|d| d.genres.clone())
        .filter(|g| !g.is_empty())
        .or_else(|| summary.map(|s| s.genres.clone()))
        .unwrap_or_default();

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
        if is_series {
            "Dizi".to_string()
        } else {
            "Film".to_string()
        }
    } else {
        facts.join(" · ")
    };

    let raw_synopsis = detail
        .and_then(|d| d.description.as_deref())
        .or_else(|| summary.and_then(|s| s.description.as_deref()))
        .map(sanitize_synopsis_source)
        .filter(|s| !s.is_empty());
    let has_tr_synopsis = raw_synopsis
        .as_deref()
        .map(|s| app.has_turkish_translation(s))
        .unwrap_or(false);
    let synopsis = raw_synopsis
        .as_deref()
        .map(|s| truncate_words(&app.display_text_tr(s), 235));

    let director_line: Option<String> = detail
        .map(|d| d.director.iter().take(2).cloned().collect::<Vec<_>>())
        .filter(|v| !v.is_empty())
        .map(|v| v.join(", "));
    let cast_line: Option<String> = detail
        .map(|d| d.cast.iter().take(5).map(|c| c.name.clone()).collect::<Vec<_>>())
        .filter(|v| !v.is_empty())
        .map(|v| v.join(", "));

    let reviews_count = app
        .reviews_for_id(&id)
        .map(|b| b.reviews.len())
        .filter(|&n| n > 0);
    let banner_preview_key = format!("drawer:{id}");
    let banner_live_frame = app.active_preview_frame_for(&banner_preview_key).cloned();
    let banner_has_video = banner_live_frame.is_some();
    let banner_preview_active = app.is_preview_active_for(&banner_preview_key);
    let banner_preview_muted = app.is_preview_muted();

    let in_library = !id.is_empty() && app.is_in_library(&id);
    let lib_entry_status = app.library.get(&id).and_then(|e| e.status);
    let summary_for_toggle: Option<MetaSummary> = detail
        .map(|d| d.to_summary())
        .or_else(|| summary.cloned());

    // Resolve active season and episodes for series
    let seasons: Vec<u32> = detail
        .map(|d| {
            let mut s: Vec<u32> = d.seasons.iter().copied().filter(|&n| n > 0).collect();
            if s.is_empty() && !d.seasons.is_empty() {
                s = d.seasons.clone();
            }
            s
        })
        .unwrap_or_default();
    let active_season = if seasons.contains(&app.preview_season) {
        app.preview_season
    } else {
        seasons.first().copied().unwrap_or(1)
    };
    let season_episodes = detail
        .map(|d| d.episodes_for_season(active_season))
        .unwrap_or_default();

    let primary_mt = media_type.clone();
    let primary_id = id.clone();
    let detail_mt = media_type.clone();
    let detail_id = id.clone();
    let trailer_meta_opt = detail.cloned();
    let trailer_mt = media_type.clone();
    let trailer_id = id.clone();
    let trailer_title = title.clone();
    let trailer_yt = detail.and_then(|d| d.trailer_yt_id.clone());
    let banner_hover_mt = media_type.clone();
    let banner_hover_id = id.clone();
    let banner_hover_title = title.clone();
    let banner_hover_yt = trailer_yt.clone();
    let banner_fs_mt = media_type.clone();
    let banner_fs_id = id.clone();
    let banner_fs_title = title.clone();
    let banner_fs_yt = trailer_yt.clone();

    let sheet_bg = t.bg_sheet;
    let fallback_bg = t.bg_elevated;
    let cta_hover = t.cta_bg_hover;
    let glass_hover = t.bg_surface_hover;
    let control_hover = t.bg_control_hover;
    let text_primary = t.text_primary;

    let sheet_w_px = (app.viewport_width_px.max(960.0) * 0.28).clamp(480.0, 560.0);

    Some(
        div()
            .id("preview-drawer-backdrop")
            .absolute()
            .inset_0()
            .bg(rgba(0x0000007a))
            .occlude()
            .flex()
            .flex_row()
            .justify_end()
            .items_stretch()
            .p(t.s(12.0))
            .on_click(cx.listener(|this, _, _, cx| {
                this.close_quick_preview(cx);
            }))
            // Right-Anchored Floating Frosted Cinema Sheet
            .child(
                div()
                    .id("preview-drawer-sheet")
                    .w(px(sheet_w_px.round()))
                    .max_w(gpui::relative(0.92))
                    .h_full()
                    .rounded(px(16.0))
                    .bg(sheet_bg)
                    .border_1()
                    .border_color(t.border_strong)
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
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }))
                    // Single smooth-scrollable cinema sheet canvas
                    .child(
                        div()
                            .id("preview-drawer-scroll")
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .overflow_hidden()
                            .track_scroll(app.preview_drawer_scroll.handle())
                            .on_scroll(cx.listener(|this, ev, _, cx| {
                                if this.preview_drawer_scroll.on_vertical_wheel(ev) {
                                    this.note_scroll_activity();
                                    cx.notify();
                                }
                                cx.stop_propagation();
                            }))
                            .child(
                                div()
                                    .w_full()
                                    .flex_shrink_0()
                                    .flex()
                                    .flex_col()
                            // 1. Top 16:9 Full-Bleed Cinema Backdrop (with Live Hover Trailer!)
                            .child(
                                div()
                                    .id("preview-drawer-banner")
                                    .relative()
                                    .w_full()
                                    .h(t.s(212.0))
                                    .flex_shrink_0()
                                    .bg(t.bg_elevated)
                                    .overflow_hidden()
                                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                        this.on_preview_banner_hover(
                                            *hovered,
                                            banner_hover_mt.clone(),
                                            banner_hover_id.clone(),
                                            banner_hover_title.clone(),
                                            banner_hover_yt.clone(),
                                            cx,
                                        );
                                    }))
                                    .when_some(bg_url.clone(), |el, url| {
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
                                    // Live inline muted trailer video layer directly inside the top banner
                                    .when_some(banner_live_frame, |el, frame| {
                                        el.child(
                                            div().absolute().inset_0().child(
                                                img(frame.image)
                                                    .size_full()
                                                    .object_fit(ObjectFit::Cover),
                                            ),
                                        )
                                    })
                                    // Smooth fade into dark sheet surface
                                    .child(
                                        div().absolute().inset_0().bg(linear_gradient(
                                            180.0,
                                            linear_color_stop(sheet_bg.alpha(0.10), 0.08),
                                            linear_color_stop(sheet_bg, 0.99),
                                        )),
                                    )
                                    // Subtle top scrim for close & inline trailer button legibility
                                    .child(
                                        div()
                                            .absolute()
                                            .top_0()
                                            .left_0()
                                            .right_0()
                                            .h(px(64.0))
                                            .bg(linear_gradient(
                                                180.0,
                                                linear_color_stop(rgba(0x00000078), 0.0),
                                                linear_color_stop(rgba(0x00000000), 1.0),
                                            )),
                                    )
                                    // Optional quiet Random Pick eyebrow at top-left
                                    .when(app.preview_is_random, |el| {
                                        el.child(
                                            div()
                                                .absolute()
                                                .top(t.s(14.0))
                                                .left(t.s(16.0))
                                                .px(t.s(10.0))
                                                .py(px(4.0))
                                                .rounded(px(6.0))
                                                .bg(rgba(0x09090cd4))
                                                .border_1()
                                                .border_color(rgba(0xffffff22))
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
                                                        .text_size(t.s(10.5))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(rgb(0xf5f5f7))
                                                        .child("RASTGELE ÖNERİ"),
                                                ),
                                        )
                                    })
                                    // Floating top-right controls: inline trailer Mute/Tam Ekran + Close
                                    .child(
                                        div()
                                            .absolute()
                                            .top(t.s(14.0))
                                            .right(t.s(14.0))
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(t.s(6.0))
                                            .when(banner_preview_active, |row| {
                                                row.child(
                                                    div()
                                                        .h(t.s(28.0))
                                                        .px(t.s(9.0))
                                                        .rounded(t.pill_radius())
                                                        .bg(rgba(0x09090cd4))
                                                        .border_1()
                                                        .border_color(rgba(0xffffff26))
                                                        .flex()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(px(5.0))
                                                        .child(
                                                            div()
                                                                .w(px(5.0))
                                                                .h(px(5.0))
                                                                .rounded_full()
                                                                .bg(if banner_has_video {
                                                                    t.accent
                                                                } else {
                                                                    t.status_warn
                                                                }),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_size(t.s(10.0))
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(rgb(0xf5f5f7))
                                                                .child(if banner_has_video {
                                                                    "FRAGMAN"
                                                                } else {
                                                                    "YÜKLENİYOR"
                                                                }),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .id("preview-banner-mute")
                                                        .w(t.s(30.0))
                                                        .h(t.s(30.0))
                                                        .rounded_full()
                                                        .bg(rgba(0x09090cd4))
                                                        .border_1()
                                                        .border_color(rgba(0xffffff26))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .cursor_pointer()
                                                        .hover(move |s| s.bg(glass_hover))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.toggle_preview_trailer_mute(cx);
                                                        }))
                                                        .child(icon_speaker_mini(
                                                            t.s(13.0),
                                                            rgb(0xf5f5f7),
                                                            banner_preview_muted,
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .id("preview-banner-fullscreen")
                                                        .h(t.s(30.0))
                                                        .px(t.s(10.0))
                                                        .rounded_full()
                                                        .bg(rgba(0x09090cd4))
                                                        .border_1()
                                                        .border_color(rgba(0xffffff26))
                                                        .flex()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(px(5.0))
                                                        .cursor_pointer()
                                                        .hover(move |s| s.bg(glass_hover))
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.handoff_preview_trailer_to_fullscreen(
                                                                    banner_fs_mt.clone(),
                                                                    banner_fs_id.clone(),
                                                                    banner_fs_title.clone(),
                                                                    banner_fs_yt.clone(),
                                                                    Some(window),
                                                                    cx,
                                                                );
                                                            },
                                                        ))
                                                        .child(icon_fullscreen_mini(
                                                            t.s(11.5),
                                                            rgb(0xf5f5f7),
                                                        ))
                                                        .child(
                                                            div()
                                                                .text_size(t.s(10.5))
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(rgb(0xf5f5f7))
                                                                .child("Tam Ekran"),
                                                        ),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .id("preview-drawer-close")
                                                    .w(t.s(32.0))
                                                    .h(t.s(32.0))
                                                    .rounded_full()
                                                    .bg(rgba(0x09090cc8))
                                                    .border_1()
                                                    .border_color(rgba(0xffffff26))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .cursor_pointer()
                                                    .hover(move |s| s.bg(glass_hover))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.close_quick_preview(cx);
                                                    }))
                                                    .child(icon_close(t.s(12.0), rgb(0xf5f5f7))),
                                            ),
                                    )
                                    // Bottom-left Title & Single Facts Strip
                                    .child(
                                        div()
                                            .absolute()
                                            .left(t.s(20.0))
                                            .right(t.s(20.0))
                                            .bottom(t.s(12.0))
                                            .flex()
                                            .flex_col()
                                            .gap(px(5.0))
                                            .child(
                                                div()
                                                    .text_size(t.s(24.0))
                                                    .line_height(t.s(28.0))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(t.text_primary)
                                                    .line_clamp(2)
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
                                    ),
                            )
                            // 2. Immediate Primary Action Row + Secondary Utility Row
                            .child(
                                div()
                                    .px(t.s(20.0))
                                    .pt(t.s(8.0))
                                    .pb(t.s(10.0))
                                    .flex()
                                    .flex_col()
                                    .gap(t.s(8.0))
                                    // Primary CTAs: Sayfaya Git (Detail-First!) + Fragmanı İzle + Watchlist icon
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(t.s(8.0))
                                            // Pure-white primary CTA: Sayfaya Git (NEVER auto-plays!)
                                            .child(
                                                div()
                                                    .id("preview-detail-cta")
                                                    .flex_1()
                                                    .h(t.s(40.0))
                                                    .px(t.s(18.0))
                                                    .rounded(t.pill_radius())
                                                    .bg(t.cta_bg)
                                                    .text_color(t.cta_text)
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .justify_center()
                                                    .gap(t.s(6.0))
                                                    .text_size(t.s(13.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .cursor_pointer()
                                                    .hover(move |s| s.bg(cta_hover))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        if !primary_id.is_empty() {
                                                            this.close_quick_preview(cx);
                                                            this.open_detail(
                                                                primary_mt.clone(),
                                                                primary_id.clone(),
                                                                cx,
                                                            );
                                                        }
                                                    }))
                                                    .child("Sayfaya Git")
                                                    .child(icon_chevron(
                                                        t.s(11.5),
                                                        t.cta_text,
                                                        true,
                                                    )),
                                            )
                                            // Frosted glass CTA: Fragmanı İzle (in-app 60fps GPU playback!)
                                            .child(
                                                div()
                                                    .id("preview-trailer-cta")
                                                    .flex_1()
                                                    .h(t.s(40.0))
                                                    .px(t.s(15.0))
                                                    .rounded(t.pill_radius())
                                                    .bg(t.bg_glass)
                                                    .border_1()
                                                    .border_color(t.border_strong)
                                                    .text_color(t.text_primary)
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .justify_center()
                                                    .gap(t.s(7.0))
                                                    .text_size(t.s(13.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .cursor_pointer()
                                                    .hover(move |s| s.bg(glass_hover))
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            if let Some(meta) =
                                                                trailer_meta_opt.clone()
                                                            {
                                                                this.play_trailer_for_meta(
                                                                    meta,
                                                                    Some(window),
                                                                    cx,
                                                                );
                                                            } else if !trailer_id.is_empty() {
                                                                this.play_trailer_by_id(
                                                                    trailer_mt.clone(),
                                                                    trailer_id.clone(),
                                                                    trailer_title.clone(),
                                                                    trailer_yt.clone(),
                                                                    Some(window),
                                                                    cx,
                                                                );
                                                            }
                                                        },
                                                    ))
                                                    .child(icon_film_reel(t.s(14.0), t.text_primary))
                                                    .child(if app.trailer_loading {
                                                        "Yükleniyor..."
                                                    } else {
                                                        "Fragmanı İzle"
                                                    }),
                                            )
                                            // Quiet circular Watchlist toggle (`+` / check)
                                            .when_some(summary_for_toggle, |el, sum| {
                                                el.child(
                                                    div()
                                                        .id("preview-watchlist-cta")
                                                        .w(t.s(40.0))
                                                        .h(t.s(40.0))
                                                        .flex_shrink_0()
                                                        .rounded_full()
                                                        .bg(if in_library {
                                                            t.bg_surface
                                                        } else {
                                                            t.bg_glass
                                                        })
                                                        .border_1()
                                                        .border_color(if in_library {
                                                            t.border_strong
                                                        } else {
                                                            t.border_subtle
                                                        })
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .cursor_pointer()
                                                        .hover(move |s| s.bg(glass_hover))
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.toggle_summary_in_library(
                                                                    &sum, cx,
                                                                );
                                                            },
                                                        ))
                                                        .child(if in_library {
                                                            icon_check(t.s(15.0), t.status_ok)
                                                        } else {
                                                            icon_plus(t.s(15.0), t.text_primary)
                                                        }),
                                                )
                                            }),
                                    )
                                    // Secondary utility bar: Başka Öner (if random) / Library state + Tüm Kaynaklar >
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .justify_between()
                                            .gap(t.s(10.0))
                                            .child(if app.preview_is_random {
                                                div()
                                                    .id("preview-reroll-random")
                                                    .h(t.s(30.0))
                                                    .px(t.s(10.0))
                                                    .rounded(px(7.0))
                                                    .bg(t.bg_control)
                                                    .border_1()
                                                    .border_color(t.border_hairline)
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(6.0))
                                                    .text_size(t.s(12.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(t.text_secondary)
                                                    .cursor_pointer()
                                                    .hover(move |s| {
                                                        s.bg(control_hover).text_color(text_primary)
                                                    })
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.open_random_preview(cx);
                                                    }))
                                                    .child(icon_shuffle(t.s(12.0), t.text_secondary))
                                                    .child("Başka Öner")
                                                    .into_any_element()
                                            } else if let Some(st) = lib_entry_status {
                                                div()
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(6.0))
                                                    .child(
                                                        div()
                                                            .w(px(6.0))
                                                            .h(px(6.0))
                                                            .rounded_full()
                                                            .bg(t.watch_status_color(st)),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(t.s(11.5))
                                                            .text_color(t.text_muted)
                                                            .child(format!(
                                                                "Listende · {}",
                                                                st.label_tr()
                                                            )),
                                                    )
                                                    .into_any_element()
                                            } else if in_library {
                                                div()
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(6.0))
                                                    .child(
                                                        div()
                                                            .w(px(6.0))
                                                            .h(px(6.0))
                                                            .rounded_full()
                                                            .bg(t.status_ok),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(t.s(11.5))
                                                            .text_color(t.text_muted)
                                                            .child("Listende"),
                                                    )
                                                    .into_any_element()
                                            } else {
                                                div().into_any_element()
                                            })
                                            .child(
                                                div()
                                                    .id("preview-all-sources-link")
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(4.0))
                                                    .py(px(4.0))
                                                    .text_size(t.s(12.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(t.text_secondary)
                                                    .cursor_pointer()
                                                    .hover(move |s| s.text_color(text_primary))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        if !detail_id.is_empty() {
                                                            this.close_quick_preview(cx);
                                                            this.open_detail(
                                                                detail_mt.clone(),
                                                                detail_id.clone(),
                                                                cx,
                                                            );
                                                        }
                                                    }))
                                                    .child("Tüm Kaynaklar")
                                                    .child(icon_chevron(
                                                        t.s(11.0),
                                                        t.text_muted,
                                                        true,
                                                    )),
                                            ),
                                    ),
                            )
                            // 3. Readable Turkish Synopsis + Quiet TR/Orijinal Toggle + Editorial Credits
                            .child(
                                div()
                                    .px(t.s(20.0))
                                    .py(t.s(10.0))
                                    .border_t_1()
                                    .border_color(t.border_hairline)
                                    .flex()
                                    .flex_col()
                                    .gap(t.s(8.0))
                                    .child(if let Some(plot) = synopsis {
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_start()
                                            .justify_between()
                                            .gap(t.s(10.0))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_size(t.s(12.5))
                                                    .line_height(t.s(19.0))
                                                    .text_color(t.text_secondary)
                                                    .child(plot),
                                            )
                                            .when(has_tr_synopsis, |sel| {
                                                sel.child(
                                                    div()
                                                        .id("preview-synopsis-lang-toggle")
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
                                            })
                                            .into_any_element()
                                    } else if app.preview_loading {
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(7.0))
                                            .child(
                                                div()
                                                    .w_full()
                                                    .h(px(11.0))
                                                    .rounded(px(4.0))
                                                    .bg(t.bg_surface),
                                            )
                                            .child(
                                                div()
                                                    .w(gpui::relative(0.84))
                                                    .h(px(11.0))
                                                    .rounded(px(4.0))
                                                    .bg(t.bg_surface),
                                            )
                                            .into_any_element()
                                    } else {
                                        div()
                                            .text_size(t.s(12.5))
                                            .text_color(t.text_muted)
                                            .child("Özet bilgisi mevcut değil.")
                                            .into_any_element()
                                    })
                                    .when(director_line.is_some() || cast_line.is_some(), |el| {
                                        el.child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(5.0))
                                                .when_some(director_line, |cel, dir| {
                                                    cel.child(
                                                        div()
                                                            .flex()
                                                            .flex_row()
                                                            .gap(px(6.0))
                                                            .text_size(t.s(11.5))
                                                            .child(
                                                                div()
                                                                    .flex_shrink_0()
                                                                    .text_color(t.text_muted)
                                                                    .child("Yönetmen:"),
                                                            )
                                                            .child(
                                                                div()
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .text_color(t.text_primary)
                                                                    .truncate()
                                                                    .child(dir),
                                                            ),
                                                    )
                                                })
                                                .when_some(cast_line, |cel, cast| {
                                                    cel.child(
                                                        div()
                                                            .flex()
                                                            .flex_row()
                                                            .items_start()
                                                            .gap(px(6.0))
                                                            .text_size(t.s(11.5))
                                                            .child(
                                                                div()
                                                                    .flex_shrink_0()
                                                                    .text_color(t.text_muted)
                                                                    .child("Oyuncular:"),
                                                            )
                                                            .child(
                                                                div()
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .truncate()
                                                                    .text_color(t.text_secondary)
                                                                    .child(cast),
                                                            ),
                                                    )
                                                }),
                                        )
                                    }),
                            )
                            // 4. For Series: Clean Borderless Tabs (`Bölümler` | `Yorumlar (N)`)
                            //    For Movies: Clean Editorial `İzleyici Yorumları` Section directly underneath!
                            .child(if is_series && !seasons.is_empty() {
                                let detail_owned = detail.cloned();
                                let ep_fallback_bg = t.bg_surface;
                                let row_hover = t.bg_surface_hover;
                                let showing_reviews = app.preview_tab == PreviewTab::Reviews;
                                let id_for_rev = id.clone();

                                div()
                                    .px(t.s(20.0))
                                    .pt(t.s(8.0))
                                    .pb(t.s(28.0))
                                    .border_t_1()
                                    .border_color(t.border_hairline)
                                    .flex()
                                    .flex_col()
                                    .gap(t.s(10.0))
                                    // Top Section Tabs: Bölümler | Yorumlar (N)
                                    .child(
                                        div()
                                            .w_full()
                                            .border_b_1()
                                            .border_color(t.border_hairline)
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(t.s(18.0))
                                            .child(render_text_tab(
                                                "preview-tab-episodes",
                                                "Bölümler",
                                                None,
                                                !showing_reviews,
                                                t,
                                                |this, _, _, cx| {
                                                    this.set_preview_tab(PreviewTab::Episodes, cx);
                                                },
                                                cx,
                                            ))
                                            .child(render_text_tab(
                                                "preview-tab-reviews",
                                                "Yorumlar",
                                                reviews_count,
                                                showing_reviews,
                                                t,
                                                |this, _, _, cx| {
                                                    this.set_preview_tab(PreviewTab::Reviews, cx);
                                                },
                                                cx,
                                            )),
                                    )
                                    .child(if showing_reviews {
                                        render_reviews_section_scoped(
                                            app,
                                            &id_for_rev,
                                            false,
                                            8,
                                            true,
                                            "drawer-rev",
                                            t,
                                            cx,
                                        )
                                    } else {
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(t.s(10.0))
                                            // Borderless Season Tabs
                                            .child(
                                                div()
                                                    .id("preview-season-tabs")
                                                    .w_full()
                                                    .overflow_x_scroll()
                                                    .border_b_1()
                                                    .border_color(t.border_hairline)
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .flex_row()
                                                            .items_center()
                                                            .gap(t.s(14.0))
                                                            .children(seasons.iter().map(|&s| {
                                                                let is_active = s == active_season;
                                                                render_text_tab(
                                                                    format!("preview-season-{s}"),
                                                                    format!("Sezon {s}"),
                                                                    None,
                                                                    is_active,
                                                                    t,
                                                                    move |this, _, _, cx| {
                                                                        this.select_preview_season(
                                                                            s, cx,
                                                                        );
                                                                    },
                                                                    cx,
                                                                )
                                                            })),
                                                    ),
                                            )
                                            // Clean Hairline-Separated Episode Rows (Turkish overviews!)
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(2.0))
                                                    .children(season_episodes.into_iter().map(
                                                        |ep| {
                                                            let ep_owned = ep.clone();
                                                            let meta_for_ep = detail_owned.clone();
                                                            let thumb_url = ep
                                                                .thumbnail
                                                                .clone()
                                                                .or_else(|| bg_url.clone());
                                                            let ep_heading = format!(
                                                                "B{} · {}",
                                                                ep.episode, ep.title
                                                            );
                                                            let ep_sub = ep
                                                                .overview
                                                                .as_deref()
                                                                .map(sanitize_synopsis_source)
                                                                .filter(|s| !s.is_empty())
                                                                .map(|s| {
                                                                    truncate_words(
                                                                        &app.display_text_tr(&s),
                                                                        106,
                                                                    )
                                                                })
                                                                .or_else(|| {
                                                                    ep.released.as_deref().map(
                                                                        |r| {
                                                                            r.chars()
                                                                                .take(10)
                                                                                .collect()
                                                                        },
                                                                    )
                                                                })
                                                                .unwrap_or_else(|| {
                                                                    format!(
                                                                        "Sezon {} · Bölüm {}",
                                                                        ep.season, ep.episode
                                                                    )
                                                                });

                                                            div()
                                                                .id(SharedString::from(format!(
                                                                    "preview-ep-{}-{}",
                                                                    ep.season, ep.episode
                                                                )))
                                                                .w_full()
                                                                .px(t.s(8.0))
                                                                .py(t.s(8.0))
                                                                .rounded(px(8.0))
                                                                .border_b_1()
                                                                .border_color(t.border_hairline)
                                                                .flex()
                                                                .flex_row()
                                                                .items_center()
                                                                .gap(t.s(12.0))
                                                                .cursor_pointer()
                                                                .hover(move |s| s.bg(row_hover))
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        if let Some(m) =
                                                                            meta_for_ep.clone()
                                                                        {
                                                                            this.open_detail_at_episode(
                                                                                m,
                                                                                ep_owned.clone(),
                                                                                cx,
                                                                            );
                                                                        }
                                                                    },
                                                                ))
                                                                // 16:9 Episode Still Thumbnail
                                                                .child(
                                                                    div()
                                                                        .relative()
                                                                        .w(t.s(92.0))
                                                                        .h(t.s(52.0))
                                                                        .flex_shrink_0()
                                                                        .rounded(px(6.0))
                                                                        .bg(t.bg_surface)
                                                                        .overflow_hidden()
                                                                        .when_some(
                                                                            thumb_url,
                                                                            |tel, url| {
                                                                                tel.child(
                                                                                    img(url)
                                                                                        .size_full()
                                                                                        .object_fit(
                                                                                            ObjectFit::Cover,
                                                                                        )
                                                                                        .with_loading(
                                                                                            move || {
                                                                                                div()
                                                                                                    .size_full()
                                                                                                    .bg(ep_fallback_bg)
                                                                                                    .into_any_element()
                                                                                            },
                                                                                        )
                                                                                        .with_fallback(
                                                                                            move || {
                                                                                                div()
                                                                                                    .size_full()
                                                                                                    .bg(ep_fallback_bg)
                                                                                                    .into_any_element()
                                                                                            },
                                                                                        ),
                                                                                )
                                                                            },
                                                                        )
                                                                        .child(
                                                                            div()
                                                                                .absolute()
                                                                                .inset_0()
                                                                                .bg(rgba(0x00000038))
                                                                                .flex()
                                                                                .items_center()
                                                                                .justify_center()
                                                                                .child(
                                                                                    icon_play_solid(
                                                                                        px(13.0),
                                                                                        rgba(0xf5f5f7d8),
                                                                                    ),
                                                                                ),
                                                                        ),
                                                                )
                                                                // Episode title & 1-line Turkish overview
                                                                .child(
                                                                    div()
                                                                        .flex_1()
                                                                        .min_w_0()
                                                                        .flex()
                                                                        .flex_col()
                                                                        .gap(px(3.0))
                                                                        .child(
                                                                            div()
                                                                                .text_size(t.s(12.5))
                                                                                .font_weight(
                                                                                    FontWeight::SEMIBOLD,
                                                                                )
                                                                                .text_color(
                                                                                    t.text_primary,
                                                                                )
                                                                                .truncate()
                                                                                .child(ep_heading),
                                                                        )
                                                                        .child(
                                                                            div()
                                                                                .text_size(t.s(11.0))
                                                                                .line_height(
                                                                                    t.s(15.5),
                                                                                )
                                                                                .text_color(
                                                                                    t.text_muted,
                                                                                )
                                                                                .child(ep_sub),
                                                                        ),
                                                                )
                                                                // Right-aligned subtle play chevron
                                                                .child(icon_chevron(
                                                                    t.s(13.0),
                                                                    t.text_muted,
                                                                    true,
                                                                ))
                                                        },
                                                    )),
                                            )
                                            .into_any_element()
                                    })
                                    .into_any_element()
                            } else {
                                div()
                                    .px(t.s(20.0))
                                    .pt(t.s(10.0))
                                    .pb(t.s(28.0))
                                    .border_t_1()
                                    .border_color(t.border_hairline)
                                    .child(render_reviews_section_scoped(
                                        app,
                                        &id,
                                        true,
                                        8,
                                        true,
                                        "drawer-rev",
                                        t,
                                        cx,
                                    ))
                                    .into_any_element()
                            }),
                            ),
                    ),
            )
            .into_any_element(),
    )
}
