use std::sync::Arc;

use gpui::{
    div, img, linear_color_stop, linear_gradient, prelude::*, px, rgb, rgba, AnyElement, Context,
    FontWeight, MouseButton, ObjectFit, Pixels, ScrollEvent, SharedString,
};

use crate::api::stremio::{
    format_awards_tr, metahub_background_url, metahub_logo_url, EpisodeInfo, MetaDetail,
};
use crate::app::{AetherApp, OpenDropdown, Route};
use crate::core::downloads::{DownloadItem, DownloadLiveMetrics, DownloadStatus};
use crate::core::library::{LibraryEntry, WatchStatus};
use crate::core::stream_ranker::{
    RankedStream, Resolution, SpeedTier, StreamFilter, StreamMetadata,
};
use crate::core::translate::decode_html_entities;
use crate::ui::home::render_skeleton_row_responsive;
use crate::ui::reviews::{format_date_tr, render_reviews_editorial_section};
use crate::ui::scroll::RAIL_ARROW_STEP_PX;
use crate::ui::theme::ThemeTokens;
use crate::ui::{
    compute_responsive_grid_columns, format_runtime_tr, icon_check, icon_chevron,
    icon_chevron_down, icon_close, icon_download, icon_film_reel, icon_play_solid, icon_plus,
    icon_sliders, localize_genre_tr, render_cinema_poster_card, render_dropdown_trigger,
    render_popover_item, render_popover_menu, render_text_tab, sanitize_synopsis_source,
    truncate_words,
};

/// Overscan rows kept mounted above and below the visible Detail Episodes viewport so 300-episode
/// anime and long-running series stay 120Hz silky while keeping mounted stills minimal.
const EPISODES_VIRTUAL_OVERSCAN_ROWS: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq)]
struct EpisodeVirtualWindow {
    first_row: usize,
    last_row: usize,
    top_spacer_px: f32,
    bottom_spacer_px: f32,
}

fn compute_episode_virtual_window(
    total_episodes: usize,
    cols: usize,
    grid_scroll_y: f32,
    viewport_h: f32,
    row_stride: f32,
    overscan: usize,
) -> Option<EpisodeVirtualWindow> {
    if total_episodes == 0 || cols == 0 || !row_stride.is_finite() || row_stride <= 1.0 {
        return None;
    }
    let total_rows = total_episodes.div_ceil(cols);
    let safe_scroll = if grid_scroll_y.is_finite() {
        grid_scroll_y.max(0.0)
    } else {
        0.0
    };
    let safe_vp = if viewport_h.is_finite() && viewport_h > row_stride {
        viewport_h
    } else {
        900.0_f32.max(row_stride)
    };
    let raw_first = (safe_scroll / row_stride).floor() as usize;
    let first_row = raw_first.saturating_sub(overscan).min(total_rows - 1);
    let raw_last = ((safe_scroll + safe_vp) / row_stride).ceil() as usize;
    let last_row = raw_last
        .saturating_add(overscan)
        .max(first_row)
        .min(total_rows - 1);
    let top_spacer_px = (first_row as f32) * row_stride;
    let remaining_rows = total_rows.saturating_sub(last_row + 1);
    let bottom_spacer_px = (remaining_rows as f32) * row_stride;
    Some(EpisodeVirtualWindow {
        first_row,
        last_row,
        top_spacer_px,
        bottom_spacer_px,
    })
}

/// Collects up to 3 ultra-quiet monochrome Hero micro-badges:
/// maturity rating `certificate` (from IMDb reviews bundle) + max stream capabilities
/// (`4K`, `DV` or `HDR`, `Atmos`).
fn collect_hero_micro_badges(
    certificate: Option<&str>,
    ranked: &[RankedStream],
) -> Vec<String> {
    let mut badges: Vec<String> = Vec::with_capacity(4);
    if let Some(cert) = certificate
        .map(str::trim)
        .filter(|c| !c.is_empty() && !c.eq_ignore_ascii_case("n/a"))
    {
        badges.push(cert.to_string());
    }
    let has_4k = ranked
        .iter()
        .any(|r| r.meta.resolution == Resolution::Uhd4k);
    let has_dv = ranked.iter().any(|r| r.meta.is_dv);
    let has_hdr = ranked
        .iter()
        .any(|r| r.meta.is_hdr || r.meta.is_hdr10_plus);
    let has_atmos = ranked.iter().any(|r| {
        r.meta.is_atmos
            || r.meta
                .audio_label
                .as_deref()
                .is_some_and(|a| a.to_ascii_lowercase().contains("atmos"))
    });

    if has_4k {
        badges.push("4K".to_string());
    }
    if has_dv {
        badges.push("DV".to_string());
    } else if has_hdr {
        badges.push("HDR".to_string());
    }
    if has_atmos {
        badges.push("Atmos".to_string());
    }

    badges.truncate(3);
    badges
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum HeroDownloadUiState {
    Idle,
    Active { label: String },
    Paused { pct: u8 },
    Completed { download_id: String },
}

fn resolve_hero_download_state(
    item: Option<&DownloadItem>,
    live: Option<&DownloadLiveMetrics>,
) -> HeroDownloadUiState {
    let Some(item) = item else {
        return HeroDownloadUiState::Idle;
    };
    let pct = (item.progress_fraction(live) * 100.0)
        .round()
        .clamp(0.0, 99.0) as u8;
    match &item.status {
        DownloadStatus::Completed => HeroDownloadUiState::Completed {
            download_id: item.id.clone(),
        },
        DownloadStatus::SubtitlePreparing => HeroDownloadUiState::Active {
            label: "Altyazı...".to_string(),
        },
        DownloadStatus::Queued | DownloadStatus::Resolving | DownloadStatus::Downloading => {
            HeroDownloadUiState::Active {
                label: if pct > 0 {
                    format!("%{pct} İndiriliyor")
                } else {
                    "İndiriliyor...".to_string()
                },
            }
        }
        DownloadStatus::Paused => HeroDownloadUiState::Paused { pct },
        DownloadStatus::Failed(_) => HeroDownloadUiState::Idle,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum EpisodeWatchState {
    Current { progress_ratio: f32 },
    Watched,
    Unwatched,
}

fn episode_watch_state(
    ep_season: u32,
    ep_episode: u32,
    entry: Option<&LibraryEntry>,
) -> EpisodeWatchState {
    let Some(entry) = entry else {
        return EpisodeWatchState::Unwatched;
    };
    if entry.is_episode_watched(ep_season, ep_episode) {
        return EpisodeWatchState::Watched;
    }
    if let (Some(ls), Some(le)) = (entry.last_season, entry.last_episode_num) {
        if ep_season == ls && ep_episode == le {
            let ratio = entry.progress_ratio().clamp(0.0, 1.0);
            if ratio > 0.0 || entry.resume_position_sec > 0.0 {
                return EpisodeWatchState::Current {
                    progress_ratio: ratio,
                };
            }
        }
    }
    EpisodeWatchState::Unwatched
}

const SECONDARY_STREAM_FILTERS_ALL: &[StreamFilter] = &[
    StreamFilter::HdrDv,
    StreamFilter::TrMulti,
    StreamFilter::Fast50Plus,
    StreamFilter::CachedInstant,
];

const SECONDARY_STREAM_FILTERS_FREE: &[StreamFilter] = &[
    StreamFilter::HdrDv,
    StreamFilter::TrMulti,
    StreamFilter::Fast50Plus,
];

/// Cleans raw Cinemeta synopses so HTML entities are decoded and mid-word API truncations
/// (e.g. `"...terrible fu..."`) always end on a clean word boundary.
fn clean_synopsis_display(raw: &str) -> String {
    let cleaned = sanitize_synopsis_source(raw);
    truncate_words(&cleaned, 420)
}

/// Computes responsive widescreen 16:9 episode grid metrics `(cols, card_w, still_h)`:
/// - `vw < 1720px` -> 3 columns
/// - `vw >= 1720px` -> 4 columns
/// Exact 16:9 ratio (`still_h = card_w * 0.5625`), accounting for sidebar + 80px horizontal pad.
fn compute_episode_grid_metrics(viewport_w: f32, t: &ThemeTokens) -> (usize, Pixels, Pixels) {
    let effective_vw = if viewport_w.is_finite() && viewport_w >= 400.0 {
        viewport_w
    } else {
        1440.0
    };
    let cols: usize = if effective_vw >= 1720.0 { 4 } else { 3 };
    let sidebar_w = (204.0 * t.factor).round();
    let horiz_pad = 2.0 * (40.0 * t.factor).round();
    let gap = (20.0 * t.factor).round();
    let avail = (effective_vw - sidebar_w - horiz_pad).max(360.0);
    let card_w = ((avail - 2.0 - gap * (cols as f32 - 1.0)) / cols as f32)
        .floor()
        .max((200.0 * t.factor).round());
    let still_h = (card_w * 0.5625).round();
    (cols, px(card_w), px(still_h))
}

/// Builds a clean monochrome technical spec headline for stream rows and the Top-Pick banner
/// (Resolution · DV/HDR · Service+Source · Audio · Codec — ZERO score dots or pills).
fn format_stream_tech_headline(m: &StreamMetadata) -> String {
    let mut parts: Vec<String> = Vec::new();
    if m.resolution != Resolution::Unknown {
        parts.push(m.resolution.label().to_string());
    }
    if m.is_dv {
        parts.push("DV".to_string());
    } else if m.is_hdr10_plus {
        parts.push("HDR10+".to_string());
    } else if m.is_hdr {
        parts.push("HDR".to_string());
    }
    let src_lbl = m.source.label();
    if !src_lbl.is_empty() {
        if let Some(ref svc) = m.streaming_service {
            parts.push(format!("{svc} {src_lbl}"));
        } else {
            parts.push(src_lbl.to_string());
        }
    }
    if let Some(ref audio) = m.audio_label {
        parts.push(audio.clone());
    }
    if let Some(ref codec) = m.codec {
        parts.push(codec.clone());
    }
    if parts.is_empty() {
        let fallback = if !m.release_title.trim().is_empty() {
            &m.release_title
        } else {
            &m.stream_name
        };
        decode_html_entities(fallback.trim())
    } else {
        parts.join(" · ")
    }
}

/// Quiet 6px semantic dot color for a stream's `SpeedTier` (zero neon pill clutter):
/// - `InstantHttp | Jet` -> emerald/green (`t.status_ok`)
/// - `Fast | Moderate` -> soft muted neutral (`t.text_secondary` softened)
/// - `Slow` -> calm amber (`t.status_warn`)
/// - `Unknown` -> `None`
fn speed_tier_dot_color(tier: SpeedTier, t: &ThemeTokens) -> Option<gpui::Rgba> {
    match tier {
        SpeedTier::InstantHttp | SpeedTier::Jet => Some(t.status_ok),
        SpeedTier::Fast | SpeedTier::Moderate => Some(t.text_secondary.alpha(0.70)),
        SpeedTier::Slow => Some(t.status_warn),
        SpeedTier::Unknown => None,
    }
}

/// Builds the technical spec portion of the Detail Hero `Akıllı Seçim` metadata line.
/// When `m.speed_tag_tr()` is present, omits bare `{seeders} kaynak` so the inline
/// semantic dot + `speed_tag_tr()` carries speed cleanly without duplication.
fn format_hero_smart_pick_spec(m: &StreamMetadata) -> String {
    if m.speed_tag_tr().is_none() {
        return m.spec_summary(false);
    }
    let mut parts: Vec<String> = Vec::new();
    if m.resolution != Resolution::Unknown {
        parts.push(m.resolution.label().to_string());
    }
    if m.is_dv {
        parts.push("DV".to_string());
    } else if m.is_hdr10_plus {
        parts.push("HDR10+".to_string());
    } else if m.is_hdr {
        parts.push("HDR".to_string());
    }
    let src_lbl = m.source.label();
    if !src_lbl.is_empty() {
        if let Some(ref svc) = m.streaming_service {
            parts.push(format!("{svc} {src_lbl}"));
        } else {
            parts.push(src_lbl.to_string());
        }
    }
    if let Some(ref audio) = m.audio_label {
        parts.push(audio.clone());
    }
    if let Some(ref codec) = m.codec {
        parts.push(codec.clone());
    }
    if let Some(ref sz) = m.size_label {
        parts.push(sz.clone());
    }
    if m.has_tr {
        parts.push("TR".to_string());
    } else if m.is_multi && !m.is_foreign_primary {
        parts.push("Multi".to_string());
    } else if m.is_foreign_primary {
        if let Some(first) = m.foreign_langs.first() {
            parts.push(format!("Farklı dil: {first}"));
        }
    }
    if parts.is_empty() {
        let addon = decode_html_entities(m.addon_name.trim());
        if !addon.is_empty() {
            return addon;
        }
    }
    parts.join(" · ")
}

/// Builds the concise availability line parts `(leading_size, speed_tag, trailing_meta)`
/// for Smart Pick banners (`Önerilen`, `Maks 4K`) so the `6px` semantic dot sits directly
/// next to `speed_tag_tr()` without duplicating seeder counts.
fn format_stream_smart_meta_parts(m: &StreamMetadata) -> (Option<String>, Option<String>, String) {
    let leading_size = m
        .size_label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let speed_tag = m.speed_tag_tr();

    let mut trailing: Vec<String> = Vec::new();
    if speed_tag.is_none() {
        if m.is_cached {
            if let Some(ref prov) = m.debrid_provider {
                trailing.push(format!("{prov}+"));
            } else {
                trailing.push("Anında".to_string());
            }
        } else if let Some(s) = m.seeders {
            trailing.push(format!("{s} kaynak"));
        }
    }
    if m.has_tr {
        trailing.push("TR".to_string());
    } else if m.is_multi && !m.is_foreign_primary {
        trailing.push("Multi".to_string());
    }
    let addon = decode_html_entities(m.addon_name.trim());
    if !addon.is_empty() {
        trailing.push(addon);
    }

    (leading_size, speed_tag, trailing.join(" · "))
}

/// Builds the concise availability line for the single Top-Pick banner
/// (e.g. `1.1 GB · Jet · 793 seed · TR · Torrentio` or `1.1 GB · 793 kaynak · TR · Torrentio`).
#[cfg_attr(not(test), allow(dead_code))]
fn format_stream_avail_summary(m: &StreamMetadata) -> String {
    let (leading_size, speed_tag, trailing) = format_stream_smart_meta_parts(m);
    let mut parts: Vec<String> = Vec::new();
    if let Some(sz) = leading_size {
        parts.push(sz);
    }
    if let Some(st) = speed_tag {
        parts.push(st);
    }
    if !trailing.is_empty() {
        parts.push(trailing);
    }
    parts.join(" · ")
}

/// Builds the right-aligned tabular stack `(top_label, speed_tag, bottom_tail)` for a stream row:
/// - `top_label`: `size_label` (or `RD+` / `Anında` when size is absent and cached)
/// - `speed_tag`: `m.speed_tag_tr()` (rendered beside the quiet 6px semantic dot)
/// - `bottom_tail`: remaining metadata (`TR` / `Multi` / foreign lang, or `RD+` / `{s} seed` when `speed_tag` is `None`)
fn format_stream_right_stack_parts(m: &StreamMetadata) -> (String, Option<String>, String) {
    let cache_tag = if m.is_cached {
        Some(
            m.debrid_provider
                .as_deref()
                .map(|p| format!("{p}+"))
                .unwrap_or_else(|| "Anında".to_string()),
        )
    } else {
        None
    };

    let (top, used_cache_in_top) = match (&m.size_label, &cache_tag) {
        (Some(sz), _) => (sz.clone(), false),
        (None, Some(ct)) => (ct.clone(), true),
        (None, None) => (String::new(), false),
    };

    let speed_tag = m.speed_tag_tr();
    let mut bottom_parts: Vec<String> = Vec::new();
    if speed_tag.is_none() && !used_cache_in_top {
        if let Some(ct) = cache_tag {
            bottom_parts.push(ct);
        } else if let Some(s) = m.seeders {
            bottom_parts.push(format!("{s} seed"));
        }
    }
    if m.has_tr {
        bottom_parts.push("TR".to_string());
    } else if m.is_multi && !m.is_foreign_primary {
        bottom_parts.push("Multi".to_string());
    } else if m.is_foreign_primary {
        if let Some(first) = m.foreign_langs.first() {
            bottom_parts.push(first.clone());
        }
    }

    (top, speed_tag, bottom_parts.join(" · "))
}

/// Builds the right-aligned tabular stack `(top_label, bottom_label)` for a monochrome stream row.
#[cfg_attr(not(test), allow(dead_code))]
fn format_stream_right_stack(m: &StreamMetadata) -> (String, String) {
    let (top, speed_tag, tail) = format_stream_right_stack_parts(m);
    let bottom = match (speed_tag, tail.is_empty()) {
        (Some(st), true) => st,
        (Some(st), false) => format!("{st} · {tail}"),
        (None, _) => tail,
    };
    (top, bottom)
}

/// Full-Bleed Apple TV+ x Infuse 8 x Seanime x Fladder Cinema Detail View:
/// 1. Full-Bleed Cinematic Hero Stage with transparent PNG ClearLogo, 3-layer vignette, single
///    metadata strip, Turkish synopsis, single calm action row (`Oynat`/`Devam Et`, `Fragman`,
///    `Kaynaklar`, consolidated `DetailWatchMenu` popover), quiet stream sub-caption, and decoded credits.
/// 2. Full-Width Responsive 16:9 `Bölümler` Grid directly below Hero (for series).
/// 3. Editorial 2-Column `İzleyici Yorumları` Section.
/// 4. Full-Width `Benzer Yapımlar` horizontal poster rail.
/// 5. On-Demand Right Slide-Over `Kaynaklar` Cinema Sheet (`app.detail_sources_open`).
pub fn render_detail(app: &AetherApp, t: &ThemeTokens, cx: &mut Context<AetherApp>) -> AnyElement {
    let Some(meta) = app.detail_meta.as_ref() else {
        let retry_target = match &app.route {
            Route::Detail { media_type, id } => Some((media_type.clone(), id.clone())),
            _ => None,
        };
        let cta_hover = t.cta_bg_hover;
        let control_hover = t.bg_control_hover;
        let text_primary = t.text_primary;

        if app.detail_loading && app.detail_error.is_none() {
            return div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(10.0))
                        .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(t.accent))
                        .child(
                            div()
                                .text_size(t.s(15.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_secondary)
                                .child("İçerik detayları yükleniyor..."),
                        ),
                )
                .into_any_element();
        }

        let has_error = app.detail_error.is_some();
        let heading = if has_error {
            "İçerik detayları yüklenemedi"
        } else {
            "İçerik bulunamadı"
        };
        let detail_message = app.detail_error.clone().unwrap_or_else(|| {
            "İstenen yapım bilgilerine şu an ulaşılamadı. Bağlantınızı kontrol edip tekrar deneyebilirsiniz.".to_string()
        });

        return div()
            .flex_1()
            .min_h_0()
            .w_full()
            .px(t.s(28.0))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("detail-error-card")
                    .w_full()
                    .max_w(t.s(460.0))
                    .p(t.s(28.0))
                    .rounded(t.panel_radius())
                    .bg(t.bg_elevated)
                    .border_1()
                    .border_color(t.border_subtle)
                    .shadow(t.modal_shadow())
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(t.s(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(t.s(8.0))
                            .child(
                                div()
                                    .w(px(7.0))
                                    .h(px(7.0))
                                    .rounded_full()
                                    .bg(if has_error { t.status_err } else { t.text_muted }),
                            )
                            .child(
                                div()
                                    .text_size(t.s(16.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_primary)
                                    .child(heading),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_center()
                            .text_size(t.s(12.5))
                            .line_height(t.s(19.0))
                            .text_color(if has_error {
                                t.text_secondary
                            } else {
                                t.text_muted
                            })
                            .child(detail_message),
                    )
                    .child(
                        div()
                            .pt(t.s(6.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap(t.s(10.0))
                            .when_some(retry_target, |row, (mt, id)| {
                                row.child(
                                    div()
                                        .id("detail-error-retry-btn")
                                        .h(t.s(38.0))
                                        .px(t.s(20.0))
                                        .rounded(t.pill_radius())
                                        .bg(t.cta_bg)
                                        .text_color(t.cta_text)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(t.s(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(cta_hover))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_detail(mt.clone(), id.clone(), cx);
                                        }))
                                        .child("Yeniden Dene"),
                                )
                            })
                            .child(
                                div()
                                    .id("detail-error-back-btn")
                                    .h(t.s(38.0))
                                    .px(t.s(16.0))
                                    .rounded(t.pill_radius())
                                    .bg(t.bg_control)
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .text_color(t.text_secondary)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(t.s(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(control_hover).text_color(text_primary))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.can_go_back() {
                                            this.go_back(cx);
                                        } else {
                                            this.navigate(Route::Home, cx);
                                        }
                                    }))
                                    .child("Geri Dön"),
                            ),
                    ),
            )
            .into_any_element();
    };

    let is_series = meta.media_type == "series" && !meta.episodes.is_empty();

    div()
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        // Main single-flow editorial smooth-scroll canvas
        .child(
            div()
                .id("detail-scroll-root")
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .track_scroll(app.detail_scroll.handle())
                .on_scroll(cx.listener(|this, ev, _, cx| {
                    if this.detail_scroll.on_vertical_wheel(ev) {
                        this.note_scroll_activity();
                        cx.notify();
                    }
                    cx.stop_propagation();
                }))
                .child(
                    div()
                        .relative()
                        .w_full()
                        .flex_shrink_0()
                        .pb(t.s(72.0))
                        .flex()
                        .flex_col()
                        // 1. Full-Bleed Cinematic Hero Stage
                        .child(render_detail_hero(app, meta, is_series, t, cx))
                        // 2. Full-Width Widescreen 16:9 `Bölümler` Grid (Series)
                        .when(is_series, |el| {
                            el.child(render_episodes_section(app, meta, t, cx))
                        })
                        // 3. Editorial 2-Column `İzleyici Yorumları` Section
                        .child(render_detail_reviews_section(app, meta, t, cx))
                        // 4. Full-Width `Benzer Yapımlar` Poster Rail
                        .when(
                            !app.detail_similar_items.is_empty() || app.detail_similar_loading,
                            |el| el.child(render_detail_similar_section(app, t, cx)),
                        ),
                ),
        )
        // 5. On-Demand Right Slide-Over `Kaynaklar` Cinema Sheet
        .when(app.detail_sources_open, |el| {
            el.child(render_detail_sources_sheet(app, meta, t, cx))
        })
        .into_any_element()
}

/// 1. Full-Bleed Apple TV+ x Infuse 8 Cinematic Hero Stage (`530px` on `vw >= 1700`, `490px` else).
fn render_detail_hero(
    app: &AetherApp,
    meta: &MetaDetail,
    is_series: bool,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let hero_h = if app.viewport_width_px >= 1700.0 {
        t.s(530.0)
    } else {
        t.s(490.0)
    };

    let bg_url = meta
        .background
        .clone()
        .or_else(|| metahub_background_url(&meta.id))
        .or_else(|| meta.poster.clone());
    let logo_url = meta
        .logo
        .clone()
        .or_else(|| metahub_logo_url(&meta.id));

    let decoded_title = decode_html_entities(&meta.name);
    let fallback_bg = t.bg_elevated;
    let bg_base = t.bg_base;
    let cta_hover = t.cta_bg_hover;
    let control_hover = t.bg_control_hover;
    let text_primary = t.text_primary;

    // Library state (single O(1) lookup)
    let lib_entry = app.library.get(&meta.id);
    let current_status = lib_entry.and_then(|e| e.status);
    let is_favorite = lib_entry.map(|e| e.favorite).unwrap_or(false);
    let user_rating = lib_entry.and_then(|e| e.rating);
    let user_cols: Vec<String> = lib_entry
        .map(|e| e.collections.clone())
        .unwrap_or_default();
    let last_watched_ep = lib_entry.and_then(|e| e.last_season.zip(e.last_episode_num));
    let resume_ratio = lib_entry.map(|e| e.progress_ratio()).unwrap_or(0.0);
    let has_active_resume = resume_ratio > 0.02 && resume_ratio < 0.96;

    // Resolve target episode for primary CTA on series
    let target_ep: Option<(u32, u32, String)> = if is_series {
        let wanted = app.selected_episode.or(last_watched_ep);
        wanted
            .and_then(|(s, e)| {
                meta.episodes
                    .iter()
                    .find(|ep| ep.season == s && ep.episode == e)
                    .map(|ep| (ep.season, ep.episode, ep.id.clone()))
            })
            .or_else(|| {
                meta.episodes_for_season(app.selected_season)
                    .first()
                    .map(|ep| (ep.season, ep.episode, ep.id.clone()))
            })
            .or_else(|| {
                meta.episodes
                    .first()
                    .map(|ep| (ep.season, ep.episode, ep.id.clone()))
            })
    } else {
        None
    };

    let play_preparing = app.detail_play_preparing;
    let primary_cta_label = if play_preparing {
        if let Some((s, e, _)) = target_ep.as_ref() {
            format!("Hazırlanıyor... · S{s} E{e}")
        } else {
            "Hazırlanıyor...".to_string()
        }
    } else if let Some((s, e, _)) = target_ep.as_ref() {
        let ep_resumable = has_active_resume
            && match last_watched_ep {
                Some((ls, le)) => ls == *s && le == *e,
                None => true,
            };
        if ep_resumable {
            format!("Devam Et · S{s} E{e}")
        } else {
            format!("Oynat · S{s} E{e}")
        }
    } else if has_active_resume {
        "Devam Et".to_string()
    } else {
        "Oynat".to_string()
    };

    // Single Clean Metadata Line (ZERO pill badges, plain `·` separators)
    let mut facts: Vec<String> = Vec::new();
    facts.push(if meta.media_type == "series" {
        "DİZİ".to_string()
    } else {
        "FİLM".to_string()
    });
    if let Some(y) = meta.release_info.as_ref().or(meta.year.as_ref()) {
        let trimmed = y.trim();
        if !trimmed.is_empty() {
            facts.push(trimmed.to_string());
        }
    }
    if let Some(ref rt) = meta.runtime {
        let formatted_rt = format_runtime_tr(rt);
        if !formatted_rt.is_empty() {
            facts.push(formatted_rt);
        }
    }
    if meta.media_type == "series" && !meta.seasons.is_empty() {
        let real_seasons = meta.seasons.iter().filter(|&&s| s > 0).count();
        let season_count = if real_seasons > 0 {
            real_seasons
        } else {
            meta.seasons.len()
        };
        facts.push(format!("{season_count} Sezon"));
    }
    if let Some(ref imdb) = meta.imdb_rating {
        let trimmed = imdb.trim();
        if !trimmed.is_empty() {
            facts.push(format!("IMDb {trimmed}"));
        }
    }
    if !meta.genres.is_empty() {
        let genre_str = meta
            .genres
            .iter()
            .take(3)
            .map(|g| localize_genre_tr(g))
            .collect::<Vec<_>>()
            .join(", ");
        if !genre_str.is_empty() {
            facts.push(genre_str);
        }
    }
    let facts_line = facts.join(" · ");
    let hero_certificate = app
        .reviews_for_id(&meta.id)
        .and_then(|b| b.certificate.as_deref());
    let hero_micro_badges = collect_hero_micro_badges(hero_certificate, &app.stream_rank.ranked);
    let hero_awards_line = meta.awards.as_deref().and_then(format_awards_tr);

    let (dl_sel_s, dl_sel_e) = match target_ep.as_ref() {
        Some((s, e, _)) => (Some(*s), Some(*e)),
        None => (None, None),
    };
    let hero_dl_item = app.download_item_for_media(&meta.id, dl_sel_s, dl_sel_e);
    let hero_dl_live = hero_dl_item
        .and_then(|it| app.download_metrics_for(&it.id))
        .map(Arc::as_ref);
    let hero_dl_state = resolve_hero_download_state(hero_dl_item, hero_dl_live);

    // Pre-translated 2-3 line Turkish synopsis
    let sanitized_desc = meta
        .description
        .as_deref()
        .map(sanitize_synopsis_source)
        .filter(|s| !s.is_empty());
    let has_tr_desc = sanitized_desc
        .as_deref()
        .map(|s| app.has_turkish_translation(s))
        .unwrap_or(false);
    let display_desc = sanitized_desc
        .as_deref()
        .map(|s| clean_synopsis_display(&app.display_text_tr(s)));

    // Sources trigger count + subtle quality hint + quiet sub-caption
    let playable_count = app.stream_rank.ranked.len();
    let best_quality_hint: Option<&'static str> = app
        .stream_rank
        .best
        .as_ref()
        .map(|b| b.meta.resolution)
        .filter(|&r| r != Resolution::Unknown)
        .map(Resolution::label);
    let sources_label = if playable_count > 0 {
        format!("Kaynaklar · {playable_count}")
    } else if app.streams_loading {
        "Kaynaklar...".to_string()
    } else {
        "Kaynaklar".to_string()
    };

    let best_caption_parts: Option<(String, Option<(SpeedTier, String)>)> = if play_preparing {
        Some((
            "En hızlı kaynaklar taranıyor, video otomatik başlayacak...".to_string(),
            None,
        ))
    } else {
        app.stream_rank
            .best
            .as_ref()
            .map(|b| {
                let spec = format_hero_smart_pick_spec(&b.meta);
                let prefix = if spec.is_empty() {
                    "Akıllı Seçim".to_string()
                } else {
                    format!("Akıllı Seçim · {spec}")
                };
                let speed = b.meta.speed_tag_tr().map(|tag| (b.meta.speed_tier, tag));
                (prefix, speed)
            })
            .or_else(|| {
                app.streams_loading
                    .then(|| ("En iyi kaynaklar taranıyor...".to_string(), None))
            })
    };

    // Clean decoded credits lists (clickable -> Person Filmography Sheet)
    let cast_names: Vec<String> = meta
        .cast
        .iter()
        .take(6)
        .map(|m| decode_html_entities(m.name.trim()))
        .filter(|s| !s.is_empty())
        .collect();
    let director_names: Vec<String> = meta
        .director
        .iter()
        .take(3)
        .map(|d| decode_html_entities(d.trim()))
        .filter(|s| !s.is_empty())
        .collect();
    let writer_names: Vec<String> = meta
        .writer
        .iter()
        .take(3)
        .map(|w| decode_html_entities(w.trim()))
        .filter(|s| !s.is_empty())
        .collect();

    let watch_menu_open = app.open_dropdown == OpenDropdown::DetailWatchMenu;
    let meta_for_trailer = meta.clone();
    let target_ep_for_cta = target_ep.clone();

    let title_sz = t.s(42.0);
    let title_lh = t.s(46.0);
    let logo_element: AnyElement = if let Some(url) = logo_url {
        let loading_title = decoded_title.clone();
        let fallback_title = decoded_title.clone();
        img(url)
            .h(t.s(86.0))
            .max_w(t.s(440.0))
            .object_fit(ObjectFit::Contain)
            .with_loading(move || {
                div()
                    .text_size(title_sz)
                    .line_height(title_lh)
                    .font_weight(FontWeight::BOLD)
                    .text_color(text_primary)
                    .child(loading_title.clone())
                    .into_any_element()
            })
            .with_fallback(move || {
                div()
                    .text_size(title_sz)
                    .line_height(title_lh)
                    .font_weight(FontWeight::BOLD)
                    .text_color(text_primary)
                    .child(fallback_title.clone())
                    .into_any_element()
            })
            .into_any_element()
    } else {
        div()
            .text_size(title_sz)
            .line_height(title_lh)
            .font_weight(FontWeight::BOLD)
            .text_color(text_primary)
            .child(decoded_title)
            .into_any_element()
    };

    div()
        .id("detail-hero-stage")
        .relative()
        .w_full()
        .min_h(hero_h)
        .bg(t.bg_elevated)
        .overflow_hidden()
        // Edge-to-edge full-bleed widescreen artwork (ZERO side padding, ZERO floating poster!)
        .when_some(bg_url, |el, url| {
            el.child(
                div().absolute().inset_0().child(
                    img(url)
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .with_loading(move || div().size_full().bg(fallback_bg).into_any_element())
                        .with_fallback(move || {
                            div().size_full().bg(fallback_bg).into_any_element()
                        }),
                ),
            )
        })
        // 3-Layer Cinema Vignette (leaving top-right ~42% artwork bright and luminous)
        // Layer 1a + 1b: Smooth multi-stop bottom dissolve (180 deg) into `t.bg_base`
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(gpui::relative(0.68))
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(bg_base.alpha(0.0), 0.0),
                    linear_color_stop(bg_base.alpha(0.84), 0.74),
                )),
        )
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(gpui::relative(0.32))
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(bg_base.alpha(0.0), 0.0),
                    linear_color_stop(bg_base, 0.99),
                )),
        )
        // Layer 2: Left readability scrim (90 deg: 0.86 -> 0.0 at 58%)
        .child(
            div().absolute().inset_0().bg(linear_gradient(
                90.0,
                linear_color_stop(bg_base.alpha(0.86), 0.0),
                linear_color_stop(bg_base.alpha(0.0), 0.58),
            )),
        )
        // Layer 3: Subtle top feather (60px: 0.48 -> 0.0)
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(t.s(60.0))
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(bg_base.alpha(0.48), 0.0),
                    linear_color_stop(bg_base.alpha(0.0), 1.0),
                )),
        )
        // Bottom-left Editorial Foreground Lockup
        .child(
            div()
                .relative()
                .w_full()
                .min_h(hero_h)
                .flex()
                .flex_col()
                .justify_end()
                .px(t.s(40.0))
                .pt(t.s(44.0))
                .pb(t.s(34.0))
                .child(
                    div()
                        .w_full()
                        .max_w(t.s(720.0))
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(t.s(12.0))
                        // 1. Standalone Transparent PNG Title Logo (or 42px crisp fallback)
                        .child(logo_element)
                        // 2. Single Clean Metadata Line + up to 3 Quiet 18px Outline Micro-Badges + Concise Awards
                        .when(!facts_line.is_empty() || !hero_micro_badges.is_empty(), |el| {
                            el.child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_x(t.s(10.0))
                                    .gap_y(px(5.0))
                                    .when(!facts_line.is_empty(), |row| {
                                        row.child(
                                            div()
                                                .text_size(t.s(13.5))
                                                .line_height(t.s(19.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(t.text_secondary)
                                                .child(facts_line),
                                        )
                                    })
                                    .when(!hero_micro_badges.is_empty(), |row| {
                                        row.child(
                                            div()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(5.0))
                                                .children(hero_micro_badges.into_iter().map(
                                                    |badge| {
                                                        div()
                                                            .h(t.s(18.0))
                                                            .px(px(6.0))
                                                            .rounded(px(4.0))
                                                            .bg(rgba(0x09090cb8))
                                                            .border_1()
                                                            .border_color(rgba(0xffffff3d))
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .text_size(t.s(10.0))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(rgba(0xf5f5f7eb))
                                                            .child(badge)
                                                    },
                                                )),
                                        )
                                    }),
                            )
                        })
                        .when_some(hero_awards_line, |el, awards_tr| {
                            el.child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .w(px(4.5))
                                            .h(px(4.5))
                                            .rounded_full()
                                            .bg(t.status_warn.alpha(0.75))
                                            .flex_shrink_0(),
                                    )
                                    .child(
                                        div()
                                            .text_size(t.s(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.text_secondary.alpha(0.90))
                                            .child(awards_tr),
                                    ),
                            )
                        })
                        // 3. Pre-Translated 2-3 Line Turkish Synopsis + Flush-Left Quiet Orijinal / TR Link
                        .when_some(display_desc, |el, desc| {
                            el.child(
                                div()
                                    .w_full()
                                    .max_w(t.s(620.0))
                                    .flex()
                                    .flex_col()
                                    .items_start()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .w_full()
                                            .text_size(t.s(13.5))
                                            .line_height(t.s(21.0))
                                            .text_color(rgba(0xf5f5f7dc))
                                            .text_ellipsis()
                                            .line_clamp(3)
                                            .child(desc),
                                    )
                                    .when(has_tr_desc, |col| {
                                        col.child(
                                            div()
                                                .id("detail-synopsis-lang-toggle")
                                                .px(px(5.0))
                                                .py(px(1.5))
                                                .ml(px(-5.0))
                                                .rounded(px(5.0))
                                                .text_size(t.s(11.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(t.text_muted)
                                                .cursor_pointer()
                                                .hover(move |s| {
                                                    s.bg(control_hover).text_color(text_primary)
                                                })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.toggle_show_original_text(cx);
                                                }))
                                                .child(if app.show_original_text {
                                                    "Türkçeyi Göster"
                                                } else {
                                                    "Orijinal"
                                                }),
                                        )
                                    }),
                            )
                        })
                        // 4. Single Calm Action Row (`h(44px)`, `gap(10px)`)
                        .child(
                            div()
                                .pt(px(2.0))
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap(t.s(10.0))
                                // Pure-White Primary CTA: Devam Et / Oynat / Hazırlanıyor...
                                .child(
                                    div()
                                        .id("detail-smart-play-cta")
                                        .h(t.s(44.0))
                                        .px(t.s(26.0))
                                        .rounded(t.pill_radius())
                                        .bg(if play_preparing {
                                            t.cta_bg.alpha(0.90)
                                        } else {
                                            t.cta_bg
                                        })
                                        .when(play_preparing, |btn| {
                                            btn.border_1().border_color(t.accent.alpha(0.65))
                                        })
                                        .text_color(t.cta_text)
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_center()
                                        .gap(t.s(8.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_size(t.s(13.5))
                                        .when(!play_preparing, |btn| {
                                            btn.cursor_pointer().hover(move |s| s.bg(cta_hover))
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this.detail_play_preparing {
                                                return;
                                            }
                                            if let Some((s, e, ep_id)) = target_ep_for_cta.as_ref()
                                            {
                                                this.play_episode_smart(*s, *e, ep_id.clone(), cx);
                                            } else {
                                                this.play_best_stream(cx);
                                            }
                                        }))
                                        .child(if play_preparing {
                                            div()
                                                .w(px(7.0))
                                                .h(px(7.0))
                                                .rounded_full()
                                                .bg(t.accent)
                                                .flex_shrink_0()
                                                .into_any_element()
                                        } else {
                                            icon_play_solid(t.s(12.5), t.cta_text)
                                        })
                                        .child(primary_cta_label),
                                )
                                // Frosted Secondary CTA: Fragman
                                .child(
                                    div()
                                        .id("detail-trailer-cta")
                                        .h(t.s(44.0))
                                        .px(t.s(18.0))
                                        .rounded(t.pill_radius())
                                        .bg(rgba(0xffffff14))
                                        .border_1()
                                        .border_color(rgba(0xffffff22))
                                        .text_color(t.text_primary)
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_center()
                                        .gap(t.s(8.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_size(t.s(13.0))
                                        .cursor_pointer()
                                        .hover(|s| {
                                            s.bg(rgba(0xffffff22))
                                                .border_color(rgba(0xffffff38))
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.play_trailer_for_meta(
                                                meta_for_trailer.clone(),
                                                Some(window),
                                                cx,
                                            );
                                        }))
                                        .child(icon_film_reel(t.s(14.5), t.text_primary))
                                        .child(if app.trailer_loading {
                                            "Yükleniyor..."
                                        } else {
                                            "Fragman"
                                        }),
                                )
                                // Frosted `Kaynaklar` Sheet Trigger
                                .child(
                                    div()
                                        .id("detail-sources-trigger")
                                        .h(t.s(44.0))
                                        .px(t.s(18.0))
                                        .rounded(t.pill_radius())
                                        .bg(if app.detail_sources_open {
                                            rgba(0xffffff24)
                                        } else {
                                            rgba(0xffffff14)
                                        })
                                        .border_1()
                                        .border_color(if app.detail_sources_open {
                                            rgba(0xffffff42)
                                        } else {
                                            rgba(0xffffff22)
                                        })
                                        .text_color(t.text_primary)
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_center()
                                        .gap(t.s(7.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_size(t.s(13.0))
                                        .cursor_pointer()
                                        .hover(|s| {
                                            s.bg(rgba(0xffffff22))
                                                .border_color(rgba(0xffffff38))
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_detail_sources(cx);
                                        }))
                                        .child(icon_sliders(t.s(13.5), t.text_primary))
                                        .child(sources_label)
                                        .when_some(best_quality_hint, |el, q| {
                                            el.child(
                                                div()
                                                    .text_size(t.s(11.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(t.text_secondary)
                                                    .child(q),
                                            )
                                        }),
                                )
                                // Offline Download CTA (Idle / Active / Paused / Completed)
                                .child(match hero_dl_state {
                                    HeroDownloadUiState::Idle => div()
                                        .id("detail-download-cta")
                                        .h(t.s(44.0))
                                        .px(t.s(18.0))
                                        .rounded(t.pill_radius())
                                        .bg(rgba(0xffffff14))
                                        .border_1()
                                        .border_color(rgba(0xffffff22))
                                        .text_color(t.text_primary)
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_center()
                                        .gap(t.s(7.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_size(t.s(13.0))
                                        .cursor_pointer()
                                        .hover(|s| {
                                            s.bg(rgba(0xffffff22))
                                                .border_color(rgba(0xffffff38))
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.start_smart_download_for_detail(cx);
                                        }))
                                        .child(icon_download(t.s(14.0), t.text_primary))
                                        .child("İndir")
                                        .into_any_element(),
                                    HeroDownloadUiState::Active { label } => {
                                        let accent_border = t.accent.alpha(0.55);
                                        let accent_hover = t.accent.alpha(0.28);
                                        div()
                                            .id("detail-download-cta")
                                            .h(t.s(44.0))
                                            .px(t.s(18.0))
                                            .rounded(t.pill_radius())
                                            .bg(t.accent_soft)
                                            .border_1()
                                            .border_color(accent_border)
                                            .text_color(t.text_primary)
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .justify_center()
                                            .gap(t.s(7.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_size(t.s(13.0))
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(accent_hover))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.navigate(Route::Downloads, cx);
                                            }))
                                            .child(
                                                div()
                                                    .w(px(6.0))
                                                    .h(px(6.0))
                                                    .rounded_full()
                                                    .bg(t.accent)
                                                    .flex_shrink_0(),
                                            )
                                            .child(label)
                                            .into_any_element()
                                    }
                                    HeroDownloadUiState::Paused { pct } => div()
                                        .id("detail-download-cta")
                                        .h(t.s(44.0))
                                        .px(t.s(18.0))
                                        .rounded(t.pill_radius())
                                        .bg(rgba(0xffffff14))
                                        .border_1()
                                        .border_color(rgba(0xffffff2c))
                                        .text_color(t.text_primary)
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_center()
                                        .gap(t.s(7.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_size(t.s(13.0))
                                        .cursor_pointer()
                                        .hover(|s| {
                                            s.bg(rgba(0xffffff22))
                                                .border_color(rgba(0xffffff42))
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.navigate(Route::Downloads, cx);
                                        }))
                                        .child(
                                            div()
                                                .w(px(6.0))
                                                .h(px(6.0))
                                                .rounded_full()
                                                .bg(t.status_warn)
                                                .flex_shrink_0(),
                                        )
                                        .child(format!("Duraklatıldı · %{pct}"))
                                        .into_any_element(),
                                    HeroDownloadUiState::Completed { download_id } => {
                                        let ok_bg = t.status_ok_bg;
                                        let ok_border = t.status_ok.alpha(0.48);
                                        let ok_hover = t.status_ok.alpha(0.24);
                                        div()
                                            .id("detail-download-cta")
                                            .h(t.s(44.0))
                                            .px(t.s(18.0))
                                            .rounded(t.pill_radius())
                                            .bg(ok_bg)
                                            .border_1()
                                            .border_color(ok_border)
                                            .text_color(t.text_primary)
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .justify_center()
                                            .gap(t.s(7.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_size(t.s(13.0))
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(ok_hover))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.play_offline_download(download_id.clone(), cx);
                                            }))
                                            .child(
                                                div()
                                                    .w(px(6.5))
                                                    .h(px(6.5))
                                                    .rounded_full()
                                                    .bg(t.status_ok)
                                                    .flex_shrink_0(),
                                            )
                                            .child("Çevrimdışı İzle")
                                            .into_any_element()
                                    }
                                })
                                // Compact Frosted Watch-Status Menu Trigger (`OpenDropdown::DetailWatchMenu`)
                                .child(render_watch_status_menu(
                                    app,
                                    current_status,
                                    is_favorite,
                                    user_rating,
                                    &user_cols,
                                    watch_menu_open,
                                    t,
                                    cx,
                                )),
                        )
                        // 5. Quiet Stream Sub-Caption below CTA (ZERO box / neon pills)
                        .when_some(best_caption_parts, |el, (prefix, speed_info)| {
                            el.child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .text_size(t.s(12.0))
                                            .text_color(t.text_muted)
                                            .child(prefix),
                                    )
                                    .when_some(speed_info, |row, (tier, speed_tag)| {
                                        let dot = speed_tier_dot_color(tier, t);
                                        let is_fast = matches!(
                                            tier,
                                            SpeedTier::InstantHttp | SpeedTier::Jet
                                        );
                                        row.child(
                                            div()
                                                .text_size(t.s(12.0))
                                                .text_color(t.text_muted)
                                                .child("·"),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(5.0))
                                                .when_some(dot, |badge, dot_color| {
                                                    badge.child(
                                                        div()
                                                            .w(px(6.0))
                                                            .h(px(6.0))
                                                            .rounded_full()
                                                            .bg(dot_color)
                                                            .flex_shrink_0(),
                                                    )
                                                })
                                                .child(
                                                    div()
                                                        .text_size(t.s(12.0))
                                                        .font_weight(if is_fast {
                                                            FontWeight::MEDIUM
                                                        } else {
                                                            FontWeight::NORMAL
                                                        })
                                                        .text_color(if is_fast {
                                                            t.text_secondary
                                                        } else {
                                                            t.text_muted
                                                        })
                                                        .child(speed_tag),
                                                ),
                                        )
                                    }),
                            )
                        })
                        // 6. Clean Decoded Clickable Credits Line(s)
                        .when(
                            !cast_names.is_empty()
                                || !director_names.is_empty()
                                || !writer_names.is_empty(),
                            |el| {
                                el.child(
                                    div()
                                        .pt(px(2.0))
                                        .w_full()
                                        .max_w(t.s(680.0))
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.0))
                                        .when(!cast_names.is_empty(), |cred| {
                                            cred.child(render_credit_inline(
                                                "cast",
                                                "Oyuncular:",
                                                cast_names,
                                                t,
                                                cx,
                                            ))
                                        })
                                        .when(!director_names.is_empty(), |cred| {
                                            cred.child(render_credit_inline(
                                                "director",
                                                "Yönetmen:",
                                                director_names,
                                                t,
                                                cx,
                                            ))
                                        })
                                        .when(!writer_names.is_empty(), |cred| {
                                            cred.child(render_credit_inline(
                                                "writer",
                                                "Yazar:",
                                                writer_names,
                                                t,
                                                cx,
                                            ))
                                        }),
                                )
                            },
                        ),
                ),
        )
        .into_any_element()
}

fn render_credit_inline(
    id_prefix: &'static str,
    label: &'static str,
    names: Vec<String>,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let text_primary = t.text_primary;
    let total = names.len();

    div()
        .w_full()
        .flex()
        .flex_row()
        .items_start()
        .gap(t.s(6.0))
        .text_size(t.s(12.0))
        .line_height(t.s(18.0))
        .child(
            div()
                .flex_shrink_0()
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text_muted)
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_baseline()
                .children(names.into_iter().enumerate().map(|(idx, person_name)| {
                    let click_name = person_name.clone();
                    let is_last = idx + 1 == total;
                    div()
                        .flex()
                        .flex_row()
                        .items_baseline()
                        .child(
                            div()
                                .id(SharedString::from(format!("detail-credit-{id_prefix}-{idx}")))
                                .text_color(t.text_secondary)
                                .cursor_pointer()
                                .hover(move |s| s.text_color(text_primary).underline())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_person_drawer(click_name.clone(), cx);
                                }))
                                .child(person_name),
                        )
                        .when(!is_last, |row| {
                            row.child(div().text_color(t.text_muted).child(", "))
                        })
                })),
        )
        .into_any_element()
}

/// Compact Frosted Watch-Status Menu Trigger + Consolidated `284px` Popover (`DetailWatchMenu`):
/// Houses Watch Status, Favorite, Collections, and 1..=10 Rating cleanly inside one popover.
#[allow(clippy::too_many_arguments)]
fn render_watch_status_menu(
    app: &AetherApp,
    current_status: Option<WatchStatus>,
    is_favorite: bool,
    user_rating: Option<u8>,
    user_cols: &[String],
    is_open: bool,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let hover_bg = t.bg_surface_hover;
    let control_hover = t.bg_control_hover;
    let cta_hover = t.cta_bg_hover;
    let text_primary = t.text_primary;

    div()
        .relative()
        .child(
            div()
                .id("detail-watch-menu-trigger")
                .h(t.s(44.0))
                .px(t.s(16.0))
                .rounded(t.pill_radius())
                .bg(if is_open {
                    rgba(0xffffff24)
                } else {
                    rgba(0xffffff14)
                })
                .border_1()
                .border_color(if is_open || current_status.is_some() || is_favorite {
                    rgba(0xffffff36)
                } else {
                    rgba(0xffffff22)
                })
                .text_color(t.text_primary)
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(7.0))
                .font_weight(FontWeight::MEDIUM)
                .text_size(t.s(13.0))
                .cursor_pointer()
                .hover(|s| s.bg(rgba(0xffffff22)).border_color(rgba(0xffffff38)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_dropdown(OpenDropdown::DetailWatchMenu, cx);
                }))
                .child(if let Some(st) = current_status {
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            div()
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded_full()
                                .bg(t.watch_status_color(st)),
                        )
                        .child(st.label_tr())
                        .into_any_element()
                } else if is_favorite {
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(icon_check(t.s(12.5), t.status_warn))
                        .child("Favoride")
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(icon_plus(t.s(12.5), t.text_primary))
                        .child("Listeye Ekle")
                        .into_any_element()
                })
                .when_some(user_rating, |el, r| {
                    el.child(
                        div()
                            .text_size(t.s(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_secondary)
                            .child(format!("· {r}/10")),
                    )
                })
                .child(icon_chevron_down(
                    t.s(11.0),
                    if is_open {
                        t.text_primary
                    } else {
                        t.text_secondary
                    },
                )),
        )
        .when(is_open, |el| {
            let pop_content = div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                // 1. Watch Statuses
                .child(
                    div()
                        .px(t.s(10.0))
                        .pt(px(4.0))
                        .pb(px(3.0))
                        .text_size(t.s(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_muted)
                        .child("İZLEME DURUMU"),
                )
                .children(WatchStatus::ALL.iter().map(|&st| {
                    let active = current_status == Some(st);
                    let dot = t.watch_status_color(st);
                    div()
                        .id(SharedString::from(format!("detail-st-{}", st.label_en())))
                        .w_full()
                        .h(t.s(32.0))
                        .px(t.s(10.0))
                        .rounded(px(7.0))
                        .bg(if active {
                            rgba(0xffffff16)
                        } else {
                            rgba(0x00000000)
                        })
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let next = if current_status == Some(st) {
                                None
                            } else {
                                Some(st)
                            };
                            this.set_detail_watch_status(next, cx);
                            this.close_dropdown(cx);
                        }))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(dot))
                                .child(
                                    div()
                                        .text_size(t.s(12.5))
                                        .font_weight(if active {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        })
                                        .text_color(if active {
                                            t.text_primary
                                        } else {
                                            rgba(0xe8edf5d8)
                                        })
                                        .child(st.label_tr()),
                                ),
                        )
                        .when(active, |row| row.child(icon_check(t.s(12.0), t.cta_bg)))
                }))
                .when(current_status.is_some(), |pop| {
                    pop.child(
                        div()
                            .id("detail-status-clear")
                            .w_full()
                            .h(t.s(30.0))
                            .px(t.s(10.0))
                            .rounded(px(7.0))
                            .flex()
                            .items_center()
                            .text_size(t.s(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_muted)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg).text_color(text_primary))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_detail_watch_status(None, cx);
                                this.close_dropdown(cx);
                            }))
                            .child("Durumu Temizle"),
                    )
                })
                // 2. Hairline + Favorite toggle
                .child(
                    div()
                        .mt(px(4.0))
                        .pt(px(5.0))
                        .border_t_1()
                        .border_color(t.border_hairline)
                        .child(render_popover_item(
                            "detail-favorite-toggle",
                            if is_favorite { "Favoride" } else { "Favori" },
                            is_favorite,
                            t,
                            |this, _, _, cx| {
                                this.toggle_detail_favorite(cx);
                            },
                            cx,
                        )),
                )
                // 3. Hairline + Collections toggles
                .when(!app.library.collections.is_empty(), |pop| {
                    pop.child(
                        div()
                            .mt(px(4.0))
                            .pt(px(6.0))
                            .border_t_1()
                            .border_color(t.border_hairline)
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .px(t.s(10.0))
                                    .pb(px(2.0))
                                    .text_size(t.s(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_muted)
                                    .child("LİSTELER"),
                            )
                            .children(app.library.collections.iter().map(|col| {
                                let in_col = user_cols.iter().any(|c| c == &col.id);
                                let col_id = col.id.clone();
                                render_popover_item(
                                    format!("detail-col-{}", col.id),
                                    col.name.clone(),
                                    in_col,
                                    t,
                                    move |this, _, _, cx| {
                                        this.toggle_detail_collection(col_id.clone(), cx);
                                    },
                                    cx,
                                )
                            })),
                    )
                })
                // 4. Hairline + Compact `Puanım` 1..=10 single clean row
                .child(
                    div()
                        .mt(px(4.0))
                        .pt(px(7.0))
                        .px(t.s(8.0))
                        .pb(px(5.0))
                        .border_t_1()
                        .border_color(t.border_hairline)
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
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
                                        .text_color(t.text_muted)
                                        .child(match user_rating {
                                            Some(r) => format!("PUANIM · {r}/10"),
                                            None => "PUANIM".to_string(),
                                        }),
                                )
                                .when(user_rating.is_some(), |hdr| {
                                    hdr.child(
                                        div()
                                            .id("detail-rate-clear")
                                            .text_size(t.s(10.5))
                                            .text_color(t.text_muted)
                                            .cursor_pointer()
                                            .hover(move |s| s.text_color(text_primary))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.set_detail_rating(None, cx);
                                            }))
                                            .child("Sıfırla"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(3.0))
                                .children((1u8..=10u8).map(|n| {
                                    let active = user_rating == Some(n);
                                    div()
                                        .id(SharedString::from(format!("detail-rate-{n}")))
                                        .w(t.s(22.0))
                                        .h(t.s(22.0))
                                        .rounded(px(5.0))
                                        .bg(if active {
                                            t.cta_bg
                                        } else {
                                            rgba(0x00000000)
                                        })
                                        .text_color(if active {
                                            t.cta_text
                                        } else {
                                            t.text_secondary
                                        })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(t.s(11.0))
                                        .font_weight(if active {
                                            FontWeight::BOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        })
                                        .cursor_pointer()
                                        .hover(move |s| {
                                            if active {
                                                s.bg(cta_hover)
                                            } else {
                                                s.bg(control_hover).text_color(text_primary)
                                            }
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let next = if user_rating == Some(n) {
                                                None
                                            } else {
                                                Some(n)
                                            };
                                            this.set_detail_rating(next, cx);
                                        }))
                                        .child(n.to_string())
                                })),
                        ),
                )
                .into_any_element();

            // Anchor 6px below the 44px CTA button (`top(10) + popover top(40) = 50px`)
            el.child(
                div()
                    .absolute()
                    .left_0()
                    .top(t.s(10.0))
                    .w_full()
                    .h(px(0.0))
                    .child(render_popover_menu(
                        "detail-watch-menu-popover",
                        t.s(284.0),
                        false,
                        t,
                        pop_content,
                        cx,
                    )),
            )
        })
        .into_any_element()
}

/// 2. Full-Width Widescreen 16:9 `Bölümler` Grid (Apple TV+ x Fladder x Seanime).
fn render_episodes_section(
    app: &AetherApp,
    meta: &MetaDetail,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let season_eps = meta.episodes_for_season(app.selected_season);
    let selected_season = app.selected_season;
    let season_ep_nums: Vec<u32> = season_eps
        .iter()
        .filter(|e| e.episode > 0)
        .map(|e| e.episode)
        .collect();
    let can_toggle_season = selected_season > 0 && !season_ep_nums.is_empty();
    let season_all_watched = can_toggle_season
        && app
            .library
            .is_season_all_watched(&meta.id, selected_season, &season_ep_nums);
    let lib_entry = app.library.get(&meta.id);
    let control_hover = t.bg_control_hover;
    let border_strong = t.border_strong;
    let text_primary = t.text_primary;
    let ok_hover_bg = t.status_ok.alpha(0.22);

    let fallback_art_url = meta
        .background
        .clone()
        .or_else(|| metahub_background_url(&meta.id));

    let (cols, _card_w, still_h) = compute_episode_grid_metrics(app.viewport_width_px, t);
    let col_gap = t.s(20.0);
    let row_gap_px = (20.0 * t.factor).round();
    let row_content_h = still_h.as_f32() + (84.0 * t.factor).round();
    let row_stride = row_content_h + row_gap_px;

    // Viewport Row Virtualization mirroring discover.rs / library.rs:
    // Mounts only visible rows + 2-row overscan so 300-episode anime/series stay 120Hz silky!
    let hero_h_px = if app.viewport_width_px >= 1700.0 {
        t.s(530.0).as_f32()
    } else {
        t.s(490.0).as_f32()
    };
    let grid_top_offset = hero_h_px + (76.0 * t.factor).round();
    let handle = app.detail_scroll.handle();
    let raw_scroll_y = (-handle.offset().y.as_f32()).max(0.0);
    let grid_scroll_y = (raw_scroll_y - grid_top_offset).max(0.0);
    let handle_vp_h = handle.bounds().size.height.as_f32();
    let viewport_h = if handle_vp_h.is_finite() && handle_vp_h > 64.0 {
        handle_vp_h
    } else if app.viewport_height_px.is_finite() && app.viewport_height_px > 200.0 {
        app.viewport_height_px
    } else {
        900.0
    };

    let virtual_win = compute_episode_virtual_window(
        season_eps.len(),
        cols,
        grid_scroll_y,
        viewport_h,
        row_stride,
        EPISODES_VIRTUAL_OVERSCAN_ROWS,
    );

    let mut episode_grid = div().id("detail-episode-grid").w_full().flex().flex_col();
    if let Some(win) = virtual_win {
        if win.top_spacer_px > 0.0 {
            episode_grid = episode_grid.child(
                div()
                    .w_full()
                    .h(px(win.top_spacer_px))
                    .flex_shrink_0(),
            );
        }
        for row_idx in win.first_row..=win.last_row {
            let start = row_idx * cols;
            let end = (start + cols).min(season_eps.len());
            if start >= end {
                break;
            }
            let chunk = &season_eps[start..end];
            let missing_slots = cols.saturating_sub(chunk.len());
            let mut row = div()
                .id(SharedString::from(format!("detail-ep-vrow-{row_idx}")))
                .w_full()
                .h(px(row_stride))
                .pb(px(row_gap_px))
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_start()
                .gap(col_gap);

            for ep in chunk {
                row = row.child(render_episode_card(
                    app,
                    meta,
                    ep,
                    fallback_art_url.as_deref(),
                    lib_entry,
                    still_h,
                    t,
                    cx,
                ));
            }
            for _ in 0..missing_slots {
                row = row.child(div().flex_1().min_w_0());
            }
            episode_grid = episode_grid.child(row);
        }
        if win.bottom_spacer_px > 0.0 {
            episode_grid = episode_grid.child(
                div()
                    .w_full()
                    .h(px(win.bottom_spacer_px))
                    .flex_shrink_0(),
            );
        }
    }

    div()
        .w_full()
        .px(t.s(40.0))
        .pt(t.s(20.0))
        .flex()
        .flex_col()
        .gap(t.s(18.0))
        // Header: "Bölümler" + inline borderless Season Strip left, ghost season-watched pill + "{n} bölüm" right
        .child(
            div()
                .w_full()
                .border_b_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(t.s(16.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(24.0))
                        .child(
                            div()
                                .flex_shrink_0()
                                .pb(px(4.0))
                                .text_size(t.s(19.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_primary)
                                .child("Bölümler"),
                        )
                        .child(
                            div()
                                .id("detail-season-strip")
                                .flex_1()
                                .min_w_0()
                                .overflow_x_scroll()
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(t.s(16.0))
                                        .children(meta.seasons.iter().map(|&s_num| {
                                            let active = app.selected_season == s_num;
                                            let label = if s_num == 0 {
                                                "Özel".to_string()
                                            } else {
                                                format!("Sezon {s_num}")
                                            };
                                            render_text_tab(
                                                format!("season-btn-{s_num}"),
                                                label,
                                                None,
                                                active,
                                                t,
                                                move |this, _, _, cx| {
                                                    this.select_season(s_num, cx);
                                                },
                                                cx,
                                            )
                                        })),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .pb(px(4.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(10.0))
                        .when(can_toggle_season, |row| {
                            row.child(
                                div()
                                    .id("detail-season-watched-toggle")
                                    .h(t.s(28.0))
                                    .px(t.s(11.0))
                                    .rounded(t.pill_radius())
                                    .bg(if season_all_watched {
                                        t.status_ok.alpha(0.14)
                                    } else {
                                        rgba(0x00000000)
                                    })
                                    .border_1()
                                    .border_color(if season_all_watched {
                                        t.status_ok.alpha(0.38)
                                    } else {
                                        t.border_subtle
                                    })
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .text_size(t.s(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if season_all_watched {
                                        t.status_ok
                                    } else {
                                        t.text_secondary
                                    })
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        if season_all_watched {
                                            s.bg(ok_hover_bg)
                                        } else {
                                            s.bg(control_hover)
                                                .border_color(border_strong)
                                                .text_color(text_primary)
                                        }
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_season_watched(selected_season, cx);
                                    }))
                                    .child(icon_check(
                                        t.s(11.5),
                                        if season_all_watched {
                                            t.status_ok
                                        } else {
                                            t.text_muted
                                        },
                                    ))
                                    .child(if season_all_watched {
                                        "Sezon İşaretini Kaldır"
                                    } else {
                                        "Sezonu İzlendi İşaretle"
                                    }),
                            )
                        })
                        .child(
                            div()
                                .text_size(t.s(12.0))
                                .text_color(t.text_muted)
                                .child(format!("{} bölüm", season_eps.len())),
                        ),
                ),
        )
        // Responsive virtualized 3-col / 4-col borderless 16:9 widescreen grid
        .child(episode_grid)
        .into_any_element()
}

/// Borderless 16:9 widescreen episode card with real still, top-left watched toggle, bottom scrim,
/// `Kaynaklar` micro-button, flush 3px progress rail on current episode, and editorial decoded title
/// + date + Turkish overview.
#[allow(clippy::too_many_arguments)]
fn render_episode_card(
    app: &AetherApp,
    meta: &MetaDetail,
    ep: &EpisodeInfo,
    fallback_art_url: Option<&str>,
    lib_entry: Option<&LibraryEntry>,
    still_h: Pixels,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let ep_s = ep.season;
    let ep_e = ep.episode;
    let selected = app.selected_episode == Some((ep_s, ep_e));
    let watch_state = episode_watch_state(ep_s, ep_e, lib_entry);
    let is_watched = watch_state == EpisodeWatchState::Watched;
    let current_progress = match watch_state {
        EpisodeWatchState::Current { progress_ratio } => Some(progress_ratio.max(0.05)),
        _ => None,
    };

    let detail_id = meta.id.clone();
    let media_type = meta.media_type.clone();
    let show_title = meta.name.clone();
    let show_poster = meta.poster.clone();
    let ok_border = t.status_ok.alpha(0.75);
    let ok_hover_border = t.status_ok;

    let decoded_ep_title = decode_html_entities(ep.title.trim());
    let ep_heading = if decoded_ep_title.is_empty() {
        format!("Bölüm {ep_e}")
    } else {
        format!("{ep_e}. {decoded_ep_title}")
    };

    let released_label = ep
        .released
        .as_deref()
        .map(format_date_tr)
        .filter(|s| !s.is_empty());

    let ep_overview = ep
        .overview
        .as_deref()
        .map(sanitize_synopsis_source)
        .filter(|o| !o.is_empty())
        .map(|o| truncate_words(&decode_html_entities(&app.display_text_tr(&o)), 140));

    let ep_id_play = ep.id.clone();
    let ep_id_src = ep.id.clone();
    let ep_dl_item = app.download_item_for_media(&meta.id, Some(ep_s), Some(ep_e));
    let ep_dl_live = ep_dl_item
        .and_then(|it| app.download_metrics_for(&it.id))
        .map(Arc::as_ref);
    let ep_dl_btn: AnyElement = match ep_dl_item {
        Some(dl) if dl.status.is_completed() => {
            let dl_id = dl.id.clone();
            let ok_hover = t.status_ok;
            div()
                .id(SharedString::from(format!("ep-dl-{ep_s}-{ep_e}")))
                .h(t.s(26.0))
                .px(t.s(8.5))
                .rounded(t.pill_radius())
                .bg(rgba(0x0b261cd9))
                .border_1()
                .border_color(t.status_ok.alpha(0.70))
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(5.0))
                .text_size(t.s(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(0xf5f5f7))
                .cursor_pointer()
                .hover(move |s| s.bg(rgba(0x103828eb)).border_color(ok_hover))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.play_offline_download(dl_id.clone(), cx);
                }))
                .child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(t.status_ok))
                .child("Hazır")
                .into_any_element()
        }
        Some(dl) if dl.status.is_active() => {
            let pct = (dl.progress_fraction(ep_dl_live) * 100.0)
                .round()
                .clamp(0.0, 99.0) as u8;
            let lbl = if matches!(dl.status, DownloadStatus::SubtitlePreparing) {
                "Altyazı".to_string()
            } else {
                format!("%{pct}")
            };
            let accent_border = t.accent.alpha(0.65);
            div()
                .id(SharedString::from(format!("ep-dl-{ep_s}-{ep_e}")))
                .h(t.s(26.0))
                .px(t.s(8.5))
                .rounded(t.pill_radius())
                .bg(rgba(0x09090cd8))
                .border_1()
                .border_color(accent_border)
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(5.0))
                .text_size(t.s(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(0xf5f5f7))
                .cursor_pointer()
                .hover(|s| s.bg(rgba(0x161822eb)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.navigate(Route::Downloads, cx);
                }))
                .child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(t.accent))
                .child(lbl)
                .into_any_element()
        }
        Some(dl) if dl.status.is_paused() => {
            let pct = (dl.progress_fraction(ep_dl_live) * 100.0)
                .round()
                .clamp(0.0, 99.0) as u8;
            div()
                .id(SharedString::from(format!("ep-dl-{ep_s}-{ep_e}")))
                .h(t.s(26.0))
                .px(t.s(8.5))
                .rounded(t.pill_radius())
                .bg(rgba(0x09090cb8))
                .border_1()
                .border_color(rgba(0xffffff2c))
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(5.0))
                .text_size(t.s(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(0xf5f5f7))
                .cursor_pointer()
                .hover(|s| s.bg(rgba(0x161822eb)).border_color(rgba(0xffffff4d)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.navigate(Route::Downloads, cx);
                }))
                .child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(t.status_warn))
                .child(format!("%{pct}"))
                .into_any_element()
        }
        _ => div()
            .id(SharedString::from(format!("ep-dl-{ep_s}-{ep_e}")))
            .h(t.s(26.0))
            .px(t.s(8.5))
            .rounded(t.pill_radius())
            .bg(rgba(0x09090cb8))
            .border_1()
            .border_color(rgba(0xffffff26))
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(4.5))
            .text_size(t.s(10.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(0xf5f5f7))
            .cursor_pointer()
            .hover(|s| s.bg(rgba(0x161822eb)).border_color(rgba(0xffffff4d)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| {
                    cx.stop_propagation();
                }),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.start_download_for_episode(ep_s, ep_e, cx);
            }))
            .child(icon_download(t.s(11.0), rgb(0xf5f5f7)))
            .child("İndir")
            .into_any_element(),
    };
    let fallback_bg = t.bg_elevated;
    let atmospheric_url = fallback_art_url.map(ToOwned::to_owned);

    let still_artwork: AnyElement = if let Some(thumb_url) = ep
        .thumbnail
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(ToOwned::to_owned)
    {
        let fb_art = atmospheric_url.clone();
        img(thumb_url)
            .size_full()
            .object_fit(ObjectFit::Cover)
            .with_loading(move || div().size_full().bg(fallback_bg).into_any_element())
            .with_fallback(move || {
                render_atmospheric_episode_fallback(fb_art.clone(), fallback_bg)
            })
            .into_any_element()
    } else {
        render_atmospheric_episode_fallback(atmospheric_url, fallback_bg)
    };

    let ep_preparing = selected && app.detail_play_preparing;
    let rest_border = if ep_preparing {
        t.accent.alpha(0.80)
    } else if selected {
        rgba(0xffffff3d)
    } else {
        rgba(0xffffff0e)
    };
    let hover_border = rgba(0xffffff42);
    let bottom_label_offset = if current_progress.is_some() {
        t.s(11.0)
    } else {
        t.s(9.0)
    };

    div()
        .id(SharedString::from(format!("ep-{ep_s}-{ep_e}")))
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.play_episode_smart(ep_s, ep_e, ep_id_play.clone(), cx);
        }))
        // 16:9 Widescreen Episode Still
        .child(
            div()
                .relative()
                .w_full()
                .h(still_h)
                .rounded(t.card_radius())
                .bg(t.bg_elevated)
                .border_1()
                .border_color(rest_border)
                .overflow_hidden()
                .hover(move |s| s.border_color(hover_border))
                .child(div().absolute().inset_0().child(still_artwork))
                // Bottom feather scrim for quiet episode number + watch state legibility
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(t.s(64.0))
                        .bg(linear_gradient(
                            180.0,
                            linear_color_stop(rgba(0x00000000), 0.0),
                            linear_color_stop(rgba(0x000000b8), 1.0),
                        )),
                )
                // Top-left 26×26 circular per-episode watched toggle (1-click mark watched without playback)
                .when(ep_s > 0 && ep_e > 0, |still| {
                    still.child(
                        div()
                            .id(SharedString::from(format!("ep-watch-{ep_s}-{ep_e}")))
                            .absolute()
                            .top(t.s(8.0))
                            .left(t.s(8.0))
                            .w(t.s(26.0))
                            .h(t.s(26.0))
                            .rounded_full()
                            .bg(if is_watched {
                                rgba(0x0b261cd9)
                            } else {
                                rgba(0x09090ca8)
                            })
                            .border_1()
                            .border_color(if is_watched {
                                ok_border
                            } else {
                                rgba(0xffffff28)
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| {
                                if is_watched {
                                    s.bg(rgba(0x103828eb)).border_color(ok_hover_border)
                                } else {
                                    s.bg(rgba(0x161822eb)).border_color(rgba(0xffffff5c))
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
                                this.toggle_episode_watched(
                                    &detail_id,
                                    &media_type,
                                    &show_title,
                                    show_poster.clone(),
                                    ep_s,
                                    ep_e,
                                    cx,
                                );
                            }))
                            .child(icon_check(
                                t.s(11.5),
                                if is_watched {
                                    t.status_ok
                                } else {
                                    rgba(0xf5f5f766)
                                },
                            )),
                    )
                })
                // Top-right frosted `İndir` + `Kaynaklar` micro-buttons
                .child(
                    div()
                        .absolute()
                        .top(t.s(8.0))
                        .right(t.s(8.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(ep_dl_btn)
                        .child(
                            div()
                                .id(SharedString::from(format!("ep-src-{ep_s}-{ep_e}")))
                                .h(t.s(26.0))
                                .px(t.s(9.5))
                                .rounded(t.pill_radius())
                                .bg(rgba(0x09090cb8))
                                .border_1()
                                .border_color(rgba(0xffffff26))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(t.s(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(0xf5f5f7))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0x161822eb)).border_color(rgba(0xffffff4d)))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|_, _, _, cx| {
                                        cx.stop_propagation();
                                    }),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.open_sources_for_episode(ep_s, ep_e, ep_id_src.clone(), cx);
                                }))
                                .child("Kaynaklar"),
                        ),
                )
                // Bottom-left `BÖLÜM {n}` + Bottom-right `Kaldığın Yer` / `İzlendi`
                .child(
                    div()
                        .absolute()
                        .left(t.s(12.0))
                        .right(t.s(12.0))
                        .bottom(bottom_label_offset)
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(t.s(8.0))
                        .child(
                            div()
                                .text_size(t.s(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgba(0xf5f5f7e8))
                                .child(format!("BÖLÜM {ep_e}")),
                        )
                        .when(ep_preparing, |row| {
                            row.child(
                                div()
                                    .px(t.s(8.0))
                                    .py(px(2.5))
                                    .rounded(t.pill_radius())
                                    .bg(rgba(0x09090cd8))
                                    .border_1()
                                    .border_color(t.accent.alpha(0.55))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .w(px(5.5))
                                            .h(px(5.5))
                                            .rounded_full()
                                            .bg(t.accent),
                                    )
                                    .child(
                                        div()
                                            .text_size(t.s(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(0xf5f5f7))
                                            .child("Hazırlanıyor..."),
                                    ),
                            )
                        })
                        .when(
                            !ep_preparing
                                && matches!(watch_state, EpisodeWatchState::Current { .. }),
                            |row| {
                                row.child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.0))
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
                                                .child("Kaldığın Yer"),
                                        ),
                                )
                            },
                        )
                        .when(!ep_preparing && watch_state == EpisodeWatchState::Watched, |row| {
                            row.child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(icon_check(t.s(10.5), rgba(0xf5f5f7cc)))
                                    .child(
                                        div()
                                            .text_size(t.s(10.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgba(0xf5f5f7cc))
                                            .child("İzlendi"),
                                    ),
                            )
                        }),
                )
                // Flush 3px bottom `t.accent` progress rail on current episode
                .when_some(current_progress, |still, ratio| {
                    still.child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(px(3.0))
                            .bg(rgba(0xffffff24))
                            .child(div().h_full().w(gpui::relative(ratio)).bg(t.accent)),
                    )
                }),
        )
        // Editorial Text Below Still (ZERO card background/border!)
        .child(
            div()
                .pt(t.s(10.0))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .items_baseline()
                        .justify_between()
                        .gap(t.s(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(t.s(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(match watch_state {
                                    EpisodeWatchState::Watched if !selected => t.text_secondary,
                                    _ => t.text_primary,
                                })
                                .truncate()
                                .child(ep_heading),
                        )
                        .when_some(released_label, |row, rel| {
                            row.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(t.s(11.0))
                                    .text_color(t.text_muted)
                                    .child(rel),
                            )
                        }),
                )
                .when_some(ep_overview, |col, ov| {
                    col.child(
                        div()
                            .w_full()
                            .text_size(t.s(12.0))
                            .line_height(t.s(17.5))
                            .text_color(t.text_secondary)
                            .text_ellipsis()
                            .line_clamp(2)
                            .child(ov),
                    )
                }),
        )
        .into_any_element()
}

fn render_atmospheric_episode_fallback(
    bg_url: Option<String>,
    fallback_bg: gpui::Rgba,
) -> AnyElement {
    div()
        .relative()
        .size_full()
        .bg(fallback_bg)
        .when_some(bg_url, |el, url| {
            el.child(
                div().absolute().inset_0().child(
                    img(url)
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .with_loading(move || div().size_full().bg(fallback_bg).into_any_element())
                        .with_fallback(move || {
                            div().size_full().bg(fallback_bg).into_any_element()
                        }),
                ),
            )
            .child(div().absolute().inset_0().bg(rgba(0x09090c88)))
        })
        .into_any_element()
}

/// 3. On-Demand Right Slide-Over `Kaynaklar` Cinema Sheet (`app.detail_sources_open`).
fn render_detail_sources_sheet(
    app: &AetherApp,
    meta: &MetaDetail,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let has_debrid = app.config.has_debrid;
    let secondary_filters = if has_debrid {
        SECONDARY_STREAM_FILTERS_ALL
    } else {
        SECONDARY_STREAM_FILTERS_FREE
    };
    let mut effective_filter = app.stream_filter.clone();
    if !has_debrid && effective_filter.filter == StreamFilter::CachedInstant {
        effective_filter.filter = StreamFilter::All;
    }

    let filtered_streams = app.filtered_detail_streams();
    let filter_popover_open = app.open_dropdown == OpenDropdown::DetailStreamFilter;
    let secondary_active = secondary_filters.contains(&effective_filter.filter);
    let extra_filter_count =
        usize::from(secondary_active) + usize::from(effective_filter.clean_only);
    let filter_trigger_value = if secondary_active {
        effective_filter.filter.label_tr()
    } else {
        "Filtre"
    };

    let status_subtitle = {
        let hidden_debrid = app.stream_rank.hidden_debrid_count;
        let skipped_debrid = app.stream_report.skipped_debrid_addons;
        let debrid_suffix = if hidden_debrid > 0 {
            format!(" · {hidden_debrid} Debrid gizlendi")
        } else if !has_debrid && skipped_debrid > 0 {
            " · Debrid kapalı".to_string()
        } else {
            String::new()
        };

        if app.streams_loading {
            let found = app.stream_rank.ranked.len();
            let ok_count = app
                .stream_report
                .addon_results
                .iter()
                .filter(|r| r.ok)
                .count();
            let done_count = app.stream_report.addon_results.len();
            if found > 0 {
                format!(
                    "{found} kaynak · {ok_count} eklenti · devam ediyor...{debrid_suffix}"
                )
            } else if done_count > 0 {
                format!("{done_count} eklenti tarandı · aranıyor...{debrid_suffix}")
            } else {
                format!("Eklentiler paralel sorgulanıyor...{debrid_suffix}")
            }
        } else {
            let playable = app.stream_rank.ranked.len();
            let ok_count = app
                .stream_report
                .addon_results
                .iter()
                .filter(|r| r.ok)
                .count();
            let err_count = app
                .stream_report
                .addon_results
                .iter()
                .filter(|r| !r.ok)
                .count();
            if err_count > 0 {
                format!(
                    "{playable} kaynak · {ok_count} eklenti · {err_count} zaman aşımı{debrid_suffix}"
                )
            } else {
                format!("{playable} kaynak · {ok_count} eklenti{debrid_suffix}")
            }
        }
    };

    let ep_suffix = if meta.media_type == "series" {
        app.selected_episode.map(|(s, e)| format!("· S{s} E{e}"))
    } else {
        None
    };

    let control_hover = t.bg_control_hover;
    let hover_bg = t.bg_surface_hover;
    let cta_hover = t.cta_bg_hover;
    let text_primary = t.text_primary;

    div()
        .id("detail-sources-backdrop")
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
            this.close_detail_sources(cx);
        }))
        .child(
            div()
                .id("detail-sources-sheet")
                .w(t.s(492.0))
                .max_w(gpui::relative(0.92))
                .h_full()
                .rounded(px(16.0))
                .bg(t.bg_sheet)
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
                // Sheet Header
                .child(
                    div()
                        .px(t.s(20.0))
                        .pt(t.s(18.0))
                        .pb(t.s(12.0))
                        .border_b_1()
                        .border_color(t.border_hairline)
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
                                .flex_col()
                                .gap(px(2.5))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_baseline()
                                        .gap(t.s(7.0))
                                        .child(
                                            div()
                                                .text_size(t.s(16.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.text_primary)
                                                .child("Kaynaklar"),
                                        )
                                        .when_some(ep_suffix, |hdr, ep| {
                                            hdr.child(
                                                div()
                                                    .text_size(t.s(13.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(t.text_secondary)
                                                    .child(ep),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(11.5))
                                        .text_color(t.text_muted)
                                        .truncate()
                                        .child(status_subtitle),
                                ),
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
                                        .id("detail-reload-streams")
                                        .h(t.s(30.0))
                                        .px(t.s(10.0))
                                        .rounded(px(8.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(t.s(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_secondary)
                                        .cursor_pointer()
                                        .hover(move |s| {
                                            s.bg(control_hover).text_color(text_primary)
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.reload_streams_manual(cx);
                                        }))
                                        .child("Yenile"),
                                )
                                .child(
                                    div()
                                        .id("detail-sources-close")
                                        .w(t.s(30.0))
                                        .h(t.s(30.0))
                                        .rounded_full()
                                        .bg(t.bg_control)
                                        .border_1()
                                        .border_color(t.border_hairline)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(control_hover))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.close_detail_sources(cx);
                                        }))
                                        .child(icon_close(t.s(11.5), t.text_primary)),
                                ),
                        ),
                )
                // Concise Smart Pick Banner(s): `ÖNERİLEN` + optional distinct `MAKS 4K`
                .when_some(app.stream_rank.best.as_ref(), |sheet, best| {
                    let distinct_max_quality = app.stream_rank.max_quality.as_ref().filter(|mq| {
                        mq.index != best.index
                            && (mq.meta.resolution == Resolution::Uhd4k
                                || mq.meta.is_hdr
                                || mq.meta.is_dv)
                    });

                    let best_blacklisted = app.is_stream_blacklisted(&best.stream);
                    sheet.child(
                        div()
                            .mx(t.s(20.0))
                            .mt(t.s(12.0))
                            .flex()
                            .flex_col()
                            .gap(t.s(8.0))
                            .child(render_smart_pick_card(
                                "detail-sources-best-play",
                                "ÖNERİLEN",
                                best,
                                true,
                                best_blacklisted,
                                cta_hover,
                                t,
                                cx,
                            ))
                            .when_some(distinct_max_quality, |col, mq| {
                                let mq_kicker = if mq.meta.resolution == Resolution::Uhd4k {
                                    "MAKS 4K"
                                } else {
                                    "MAKS KALİTE"
                                };
                                let mq_blacklisted = app.is_stream_blacklisted(&mq.stream);
                                col.child(render_smart_pick_card(
                                    "detail-sources-max4k-play",
                                    mq_kicker,
                                    mq,
                                    false,
                                    mq_blacklisted,
                                    cta_hover,
                                    t,
                                    cx,
                                ))
                            }),
                    )
                })
                // 1-Line Filter Bar: Borderless `Tümü | 4K | 1080p` Tabs + `Filtre` Popover
                .child(
                    div()
                        .px(t.s(20.0))
                        .pt(t.s(10.0))
                        .child(
                            div()
                                .w_full()
                                .h(t.s(40.0))
                                .border_b_1()
                                .border_color(t.border_hairline)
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
                                        .gap(t.s(16.0))
                                        .children(
                                            [
                                                ("Tümü", StreamFilter::All),
                                                ("4K", StreamFilter::Uhd4k),
                                                ("1080p", StreamFilter::Fhd1080),
                                            ]
                                            .into_iter()
                                            .map(|(lbl, flt)| {
                                                let active = effective_filter.filter == flt;
                                                render_text_tab(
                                                    format!("stream-tab-{}", flt.label_en()),
                                                    lbl,
                                                    None,
                                                    active,
                                                    t,
                                                    move |this, _, _, cx| {
                                                        this.set_stream_filter(flt, cx);
                                                        this.close_dropdown(cx);
                                                    },
                                                    cx,
                                                )
                                            }),
                                        ),
                                )
                                .child(
                                    div()
                                        .relative()
                                        .child(render_dropdown_trigger(
                                            "detail-stream-filter-dd",
                                            None,
                                            filter_trigger_value,
                                            (extra_filter_count > 0).then_some(extra_filter_count),
                                            filter_popover_open,
                                            extra_filter_count > 0,
                                            t,
                                            |this, _, _, cx| {
                                                this.toggle_dropdown(
                                                    OpenDropdown::DetailStreamFilter,
                                                    cx,
                                                );
                                            },
                                            cx,
                                        ))
                                        .when(filter_popover_open, |el| {
                                            let clean_on = effective_filter.clean_only;
                                            el.child(render_popover_menu(
                                                "detail-stream-filter-popover",
                                                t.s(246.0),
                                                true,
                                                t,
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(2.0))
                                                    .children(secondary_filters.iter().map(
                                                        |&flt| {
                                                            let selected =
                                                                effective_filter.filter == flt;
                                                            render_popover_item(
                                                                format!(
                                                                    "stream-flt-{}",
                                                                    flt.label_en()
                                                                ),
                                                                flt.label_tr(),
                                                                selected,
                                                                t,
                                                                move |this, _, _, cx| {
                                                                    let next = if selected {
                                                                        StreamFilter::All
                                                                    } else {
                                                                        flt
                                                                    };
                                                                    this.set_stream_filter(
                                                                        next, cx,
                                                                    );
                                                                    this.close_dropdown(cx);
                                                                },
                                                                cx,
                                                            )
                                                        },
                                                    ))
                                                    .child(
                                                        div()
                                                            .mt(px(4.0))
                                                            .pt(px(5.0))
                                                            .border_t_1()
                                                            .border_color(t.border_hairline)
                                                            .flex()
                                                            .flex_col()
                                                            .gap(px(2.0))
                                                            .child(render_popover_item(
                                                                "stream-flt-clean-only",
                                                                "Temiz Dil",
                                                                clean_on,
                                                                t,
                                                                |this, _, _, cx| {
                                                                    this.toggle_clean_streams(cx);
                                                                },
                                                                cx,
                                                            ))
                                                            .child(render_popover_item(
                                                                "stream-flt-show-debrid",
                                                                "Debrid Kaynaklarını Göster",
                                                                has_debrid,
                                                                t,
                                                                |this, _, _, cx| {
                                                                    this.toggle_has_debrid(cx);
                                                                    this.close_dropdown(cx);
                                                                },
                                                                cx,
                                                            )),
                                                    )
                                                    .when(extra_filter_count > 0, |pop| {
                                                        pop.child(
                                                            div()
                                                                .mt(px(4.0))
                                                                .pt(px(5.0))
                                                                .border_t_1()
                                                                .border_color(t.border_hairline)
                                                                .child(
                                                                    div()
                                                                        .id("stream-flt-reset")
                                                                        .h(t.s(28.0))
                                                                        .px(t.s(10.0))
                                                                        .rounded(px(7.0))
                                                                        .flex()
                                                                        .items_center()
                                                                        .text_size(t.s(11.5))
                                                                        .font_weight(
                                                                            FontWeight::MEDIUM,
                                                                        )
                                                                        .text_color(t.text_muted)
                                                                        .cursor_pointer()
                                                                        .hover(move |s| {
                                                                            s.bg(hover_bg)
                                                                                .text_color(
                                                                                    text_primary,
                                                                                )
                                                                        })
                                                                        .on_click(cx.listener(
                                                                            |this, _, _, cx| {
                                                                                this.stream_filter
                                                                                    .filter =
                                                                                    StreamFilter::All;
                                                                                this.stream_filter
                                                                                    .clean_only =
                                                                                    false;
                                                                                this.close_dropdown(
                                                                                    cx,
                                                                                );
                                                                                cx.notify();
                                                                            },
                                                                        ))
                                                                        .child(
                                                                            "Filtreleri Sıfırla",
                                                                        ),
                                                                ),
                                                        )
                                                    })
                                                    .into_any_element(),
                                                cx,
                                            ))
                                        }),
                                ),
                        ),
                )
                // Smooth-Scrolling Monochrome Hairline-Divided Stream Rows
                .child(
                    div()
                        .id("detail-sources-scroll")
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_hidden()
                        .track_scroll(app.detail_sources_scroll.handle())
                        .on_scroll(cx.listener(|this, ev, _, cx| {
                            if this.detail_sources_scroll.on_vertical_wheel(ev) {
                                this.note_scroll_activity();
                                cx.notify();
                            }
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .w_full()
                                .flex_shrink_0()
                                .px(t.s(10.0))
                                .pt(t.s(4.0))
                                .pb(t.s(24.0))
                                .flex()
                                .flex_col()
                                .child(if app.streams_loading && filtered_streams.is_empty() {
                                    div()
                                        .px(t.s(10.0))
                                        .py(t.s(28.0))
                                        .flex()
                                        .justify_center()
                                        .text_size(t.s(12.5))
                                        .text_color(t.text_muted)
                                        .child("Kaynaklar taranıyor...")
                                        .into_any_element()
                                } else if filtered_streams.is_empty() {
                                    let empty_msg = if app.stream_rank.ranked.is_empty()
                                        && !has_debrid
                                        && (app.stream_rank.hidden_debrid_count > 0
                                            || app.stream_report.skipped_debrid_addons > 0)
                                    {
                                        "Ücretsiz P2P/HTTP kaynağı bulunamadı (Debrid kaynakları kapalı). Torrentio / Torrentio Lite kurabilir veya Filtre menüsünden Debrid kaynaklarını açabilirsin."
                                    } else {
                                        "Bu filtrede oynatılabilir kaynak yok. Filtreyi 'Tümü' yapabilir veya Eklentiler sayfasından Stremio hesabını bağlayabilirsin."
                                    };
                                    div()
                                        .px(t.s(10.0))
                                        .py(t.s(24.0))
                                        .text_size(t.s(12.5))
                                        .line_height(t.s(19.0))
                                        .text_color(t.text_muted)
                                        .child(empty_msg)
                                        .into_any_element()
                                } else {
                                    div()
                                        .flex()
                                        .flex_col()
                                        .children(
                                            filtered_streams.iter().take(60).enumerate().map(
                                                |(idx, ranked)| {
                                                    let blacklisted =
                                                        app.is_stream_blacklisted(&ranked.stream);
                                                    render_stream_row(
                                                        idx,
                                                        ranked,
                                                        blacklisted,
                                                        t,
                                                        cx,
                                                    )
                                                },
                                            ),
                                        )
                                        .into_any_element()
                                })
                                // Isolated External Helpers calmly tucked below
                                .when(!app.stream_rank.external.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .mx(t.s(10.0))
                                            .mt(t.s(12.0))
                                            .pt(t.s(12.0))
                                            .border_t_1()
                                            .border_color(t.border_hairline)
                                            .flex()
                                            .flex_col()
                                            .gap(t.s(5.0))
                                            .child(
                                                div()
                                                    .text_size(t.s(10.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.text_muted)
                                                    .child(format!(
                                                        "HARİCİ BAĞLANTILAR ({})",
                                                        app.stream_rank.external.len()
                                                    )),
                                            )
                                            .children(app.stream_rank.external.iter().take(3).map(
                                                |ext| {
                                                    let addon = decode_html_entities(
                                                        ext.meta.addon_name.trim(),
                                                    );
                                                    let title = decode_html_entities(
                                                        ext.meta.release_title.trim(),
                                                    );
                                                    div()
                                                        .py(px(3.0))
                                                        .text_size(t.s(11.5))
                                                        .text_color(t.text_muted)
                                                        .truncate()
                                                        .child(format!("{addon} · {title}"))
                                                },
                                            )),
                                    )
                                }),
                        ),
                ),
        )
        .into_any_element()
}

/// Renders a clean monochrome smart-pick card (`ÖNERİLEN` / `MAKS 4K`) inside the Slide-Over
/// `Kaynaklar` sheet with `speed_tag_tr()` and a quiet `6px` semantic dot (ZERO neon pills).
#[allow(clippy::too_many_arguments)]
fn render_smart_pick_card(
    button_id: &'static str,
    kicker: &'static str,
    ranked: &RankedStream,
    primary: bool,
    blacklisted: bool,
    cta_hover: gpui::Rgba,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let stream_copy = ranked.clone();
    let dl_stream = ranked.clone();
    let dl_btn_id = SharedString::from(format!("{button_id}-dl"));
    let dl_btn_sz = if primary { t.s(34.0) } else { t.s(32.0) };
    let headline = format_stream_tech_headline(&ranked.meta);
    let (leading_size, speed_tag, trailing) = format_stream_smart_meta_parts(&ranked.meta);
    let dot_color = speed_tier_dot_color(ranked.meta.speed_tier, t);
    let is_fast = matches!(
        ranked.meta.speed_tier,
        SpeedTier::InstantHttp | SpeedTier::Jet
    );
    let has_meta = leading_size.is_some() || speed_tag.is_some() || !trailing.is_empty();
    let has_leading = leading_size.is_some();
    let has_speed = speed_tag.is_some();

    div()
        .px(t.s(14.0))
        .py(t.s(10.5))
        .rounded(px(10.0))
        .bg(if primary {
            rgba(0xffffff0a)
        } else {
            rgba(0xffffff05)
        })
        .when(!primary, |card| {
            card.border_1().border_color(t.border_hairline)
        })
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
                .flex_col()
                .gap(px(2.5))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(t.s(6.0))
                        .child(
                            div()
                                .text_size(t.s(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_muted)
                                .child(kicker),
                        )
                        .when(blacklisted, |row| {
                            row.child(render_blacklisted_source_chip(t))
                        }),
                )
                .child(
                    div()
                        .text_size(t.s(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_primary)
                        .truncate()
                        .child(headline),
                )
                .when(has_meta, |col| {
                    col.child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .when_some(leading_size, |row, sz| {
                                row.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(t.s(11.5))
                                        .text_color(t.text_secondary)
                                        .child(sz),
                                )
                            })
                            .when(has_leading && has_speed, |row| {
                                row.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(t.s(11.5))
                                        .text_color(t.text_muted)
                                        .child("·"),
                                )
                            })
                            .when_some(speed_tag, |row, tag| {
                                row.child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.0))
                                        .when_some(dot_color, |badge, dot| {
                                            badge.child(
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
                                                .text_size(t.s(11.5))
                                                .font_weight(if is_fast {
                                                    FontWeight::MEDIUM
                                                } else {
                                                    FontWeight::NORMAL
                                                })
                                                .text_color(if is_fast {
                                                    t.text_primary
                                                } else {
                                                    t.text_secondary
                                                })
                                                .child(tag),
                                        ),
                                )
                            })
                            .when((has_leading || has_speed) && !trailing.is_empty(), |row| {
                                row.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(t.s(11.5))
                                        .text_color(t.text_muted)
                                        .child("·"),
                                )
                            })
                            .when(!trailing.is_empty(), |row| {
                                row.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(t.s(11.5))
                                        .text_color(t.text_secondary)
                                        .truncate()
                                        .child(trailing),
                                )
                            }),
                    )
                }),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .id(dl_btn_id)
                        .flex_shrink_0()
                        .w(dl_btn_sz)
                        .h(dl_btn_sz)
                        .rounded(t.pill_radius())
                        .bg(rgba(0xffffff12))
                        .border_1()
                        .border_color(rgba(0xffffff22))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xffffff22)).border_color(rgba(0xffffff38)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| {
                                cx.stop_propagation();
                            }),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.start_download_for_ranked_stream(dl_stream.clone(), cx);
                        }))
                        .child(icon_download(t.s(13.0), t.text_primary)),
                )
                .child(if primary {
                    div()
                        .id(button_id)
                        .flex_shrink_0()
                        .h(t.s(34.0))
                        .px(t.s(16.0))
                        .rounded(t.pill_radius())
                        .bg(t.cta_bg)
                        .text_color(t.cta_text)
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(t.s(6.0))
                        .text_size(t.s(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .hover(move |s| s.bg(cta_hover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.play_ranked_stream(stream_copy.clone(), true, cx);
                        }))
                        .child(icon_play_solid(t.s(10.5), t.cta_text))
                        .child("Oynat")
                        .into_any_element()
                } else {
                    div()
                        .id(button_id)
                        .flex_shrink_0()
                        .h(t.s(32.0))
                        .px(t.s(14.0))
                        .rounded(t.pill_radius())
                        .bg(rgba(0xffffff12))
                        .border_1()
                        .border_color(rgba(0xffffff22))
                        .text_color(t.text_primary)
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(t.s(6.0))
                        .text_size(t.s(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xffffff20)).border_color(rgba(0xffffff38)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.play_ranked_stream(stream_copy.clone(), false, cx);
                        }))
                        .child(icon_play_solid(t.s(10.0), t.text_primary))
                        .child("Oynat")
                        .into_any_element()
                }),
        )
        .into_any_element()
}

/// Subtle muted chip indicating a stream timed out or failed earlier in this session (still retryable).
fn render_blacklisted_source_chip(t: &ThemeTokens) -> AnyElement {
    div()
        .px(t.s(7.0))
        .py(px(1.5))
        .rounded(px(5.0))
        .bg(rgba(0xffffff0a))
        .border_1()
        .border_color(t.border_hairline)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(
            div()
                .w(px(5.0))
                .h(px(5.0))
                .rounded_full()
                .bg(t.status_warn.alpha(0.80))
                .flex_shrink_0(),
        )
        .child(
            div()
                .text_size(t.s(10.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text_muted)
                .child("Son denemede yanıt vermedi"),
        )
        .into_any_element()
}

/// Monochrome hairline-divided stream row with quiet `6px` `SpeedTier` dot (ZERO boxes / neon pills).
fn render_stream_row(
    idx: usize,
    ranked: &RankedStream,
    blacklisted: bool,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let m = &ranked.meta;
    let headline = format_stream_tech_headline(m);
    let raw_title = if m.release_title.trim().is_empty() {
        &m.stream_name
    } else {
        &m.release_title
    };
    let addon = decode_html_entities(m.addon_name.trim());
    let release_title = decode_html_entities(raw_title.trim());
    let subline = if addon.is_empty() {
        release_title
    } else if release_title.is_empty() {
        addon
    } else {
        format!("{addon} · {release_title}")
    };

    let (right_top, right_speed_tag, right_tail) = format_stream_right_stack_parts(m);
    let dot_color = speed_tier_dot_color(m.speed_tier, t);
    let is_fast = matches!(m.speed_tier, SpeedTier::InstantHttp | SpeedTier::Jet);
    let has_right_bottom = right_speed_tag.is_some() || !right_tail.is_empty();
    let stream_copy = ranked.clone();
    let dl_stream = ranked.clone();

    div()
        .id(SharedString::from(format!("stream-row-{idx}")))
        .w_full()
        .px(t.s(10.0))
        .py(t.s(10.5))
        .rounded(px(8.0))
        .border_b_1()
        .border_color(rgba(0xffffff0c))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(t.s(14.0))
        .cursor_pointer()
        .hover(|s| s.bg(rgba(0xffffff0d)))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.play_ranked_stream(stream_copy.clone(), false, cx);
        }))
        // Left: Technical quality headline + muted addon/release subline
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.5))
                .child(
                    div()
                        .text_size(t.s(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if blacklisted {
                            t.text_secondary
                        } else {
                            t.text_primary
                        })
                        .truncate()
                        .child(headline),
                )
                .when(!subline.is_empty(), |col| {
                    col.child(
                        div()
                            .text_size(t.s(11.0))
                            .text_color(t.text_muted)
                            .truncate()
                            .child(subline),
                    )
                })
                .when(blacklisted, |col| {
                    col.child(
                        div()
                            .pt(px(2.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .child(render_blacklisted_source_chip(t)),
                    )
                }),
        )
        // Right: Monochrome tabular size/speed stack + compact `İndir` icon button
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(10.0))
                .when(!right_top.is_empty() || has_right_bottom, |el| {
                    el.child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .items_end()
                            .gap(px(2.5))
                            .when(!right_top.is_empty(), |col| {
                                col.child(
                                    div()
                                        .text_size(t.s(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_primary)
                                        .child(right_top),
                                )
                            })
                            .when(has_right_bottom, |col| {
                                let has_speed = right_speed_tag.is_some();
                                col.child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.0))
                                        .when_some(right_speed_tag, |sub, tag| {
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
                                                    .text_size(t.s(11.0))
                                                    .font_weight(if is_fast {
                                                        FontWeight::MEDIUM
                                                    } else {
                                                        FontWeight::NORMAL
                                                    })
                                                    .text_color(if is_fast {
                                                        t.text_secondary
                                                    } else {
                                                        t.text_muted
                                                    })
                                                    .child(tag),
                                            )
                                        })
                                        .when(has_speed && !right_tail.is_empty(), |sub| {
                                            sub.child(
                                                div()
                                                    .text_size(t.s(11.0))
                                                    .text_color(t.text_muted)
                                                    .child("·"),
                                            )
                                        })
                                        .when(!right_tail.is_empty(), |sub| {
                                            sub.child(
                                                div()
                                                    .text_size(t.s(11.0))
                                                    .text_color(t.text_muted)
                                                    .child(right_tail),
                                            )
                                        }),
                                )
                            }),
                    )
                })
                .child(
                    div()
                        .id(SharedString::from(format!("stream-row-dl-{idx}")))
                        .flex_shrink_0()
                        .w(t.s(28.0))
                        .h(t.s(28.0))
                        .rounded(px(7.0))
                        .bg(rgba(0xffffff0a))
                        .border_1()
                        .border_color(t.border_hairline)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xffffff1c)).border_color(rgba(0xffffff38)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| {
                                cx.stop_propagation();
                            }),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.start_download_for_ranked_stream(dl_stream.clone(), cx);
                        }))
                        .child(icon_download(t.s(12.5), t.text_secondary)),
                ),
        )
        .into_any_element()
}

/// 4a. Editorial 2-Column `İzleyici Yorumları` Section aligned to the 40px Detail canvas grid.
fn render_detail_reviews_section(
    app: &AetherApp,
    meta: &MetaDetail,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let two_column = app.viewport_width_px >= 1360.0;

    div()
        .w_full()
        .px(t.s(40.0))
        .pt(t.s(36.0))
        .child(
            div()
                .w_full()
                .pt(t.s(26.0))
                .border_t_1()
                .border_color(t.border_hairline)
                .child(render_reviews_editorial_section(
                    app,
                    &meta.id,
                    6,
                    two_column,
                    "detail-rev",
                    t,
                    cx,
                )),
        )
        .into_any_element()
}

/// 4b. Full-Width Lazy Horizontal "Benzer Yapımlar" Poster Rail backed by `app.detail_similar_scroll`
/// with smooth horizontal wheel gliding and floating `<` / `>` arrows.
fn render_detail_similar_section(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let items = &app.detail_similar_items;
    let visible_cols = compute_responsive_grid_columns(app.viewport_width_px, t);
    let fallback_overflow = items.len() > visible_cols;
    let can_left = app.detail_similar_scroll.can_scroll_left();
    let can_right = app
        .detail_similar_scroll
        .can_scroll_right(fallback_overflow);

    let fade_0 = t.bg_base.alpha(0.0);
    let fade_edge = t.bg_base.alpha(0.90);
    let btn_hover_bg = t.bg_surface_hover;
    let btn_hover_border = rgba(0xffffff5c);
    let arrow_top = px(((t.s(272.0).as_f32() - t.s(36.0).as_f32()) * 0.5).max(80.0));

    div()
        .relative()
        .w_full()
        .px(t.s(40.0))
        .pt(t.s(32.0))
        .child(
            div()
                .w_full()
                .pt(t.s(24.0))
                .border_t_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_col()
                .gap(t.s(16.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_baseline()
                        .justify_between()
                        .gap(t.s(12.0))
                        .child(
                            div()
                                .text_size(t.s(19.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_primary)
                                .child("Benzer Yapımlar"),
                        )
                        .when(!items.is_empty(), |hdr| {
                            hdr.child(
                                div()
                                    .text_size(t.s(12.0))
                                    .text_color(t.text_muted)
                                    .child(format!("{} yapım", items.len())),
                            )
                        }),
                )
                .child(if items.is_empty() {
                    render_skeleton_row_responsive(app.viewport_width_px, t)
                } else {
                    let cards: Vec<AnyElement> = items
                        .iter()
                        .enumerate()
                        .map(|(idx, item)| {
                            let prog = app
                                .library
                                .get(&item.id)
                                .map(|e| e.progress_ratio())
                                .filter(|&r| r > 0.02 && r < 0.96);
                            render_cinema_poster_card(
                                &format!("detail-similar-{idx}-{}", item.id),
                                item,
                                prog,
                                None,
                                t,
                                cx,
                            )
                        })
                        .collect();

                    let track = div()
                        .id("detail-similar-rail")
                        .w_full()
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap(t.s(16.0))
                        .pb(t.s(4.0))
                        .overflow_hidden()
                        .track_scroll(app.detail_similar_scroll.handle())
                        .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                            if this.detail_similar_scroll.on_horizontal_wheel(ev) {
                                this.note_scroll_activity();
                                this.dismiss_hover_stage_if_unpinned(cx);
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                        .children(cards)
                        .child(div().flex_shrink_0().w(t.s(36.0)).h(px(1.0)));

                    div()
                        .relative()
                        .w_full()
                        .child(track)
                        .when(can_left, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left_0()
                                    .w(t.s(48.0))
                                    .bg(linear_gradient(
                                        90.0,
                                        linear_color_stop(fade_edge, 0.0),
                                        linear_color_stop(fade_0, 1.0),
                                    )),
                            )
                            .child(
                                div()
                                    .id("detail-similar-rail-arrow-left")
                                    .absolute()
                                    .left(px(4.0))
                                    .top(arrow_top)
                                    .w(t.s(36.0))
                                    .h(t.s(36.0))
                                    .rounded_full()
                                    .bg(rgba(0x111218e6))
                                    .border_1()
                                    .border_color(rgba(0xffffff38))
                                    .shadow(t.popover_shadow())
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.bg(btn_hover_bg).border_color(btn_hover_border)
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|_, _, _, cx| {
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.dismiss_hover_stage_if_unpinned(cx);
                                        this.detail_similar_scroll.scroll_x_by(RAIL_ARROW_STEP_PX);
                                        this.note_scroll_activity();
                                        cx.notify();
                                    }))
                                    .child(icon_chevron(t.s(14.0), t.text_primary, false)),
                            )
                        })
                        .when(can_right, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .right_0()
                                    .w(t.s(54.0))
                                    .bg(linear_gradient(
                                        90.0,
                                        linear_color_stop(fade_0, 0.0),
                                        linear_color_stop(fade_edge, 1.0),
                                    )),
                            )
                            .child(
                                div()
                                    .id("detail-similar-rail-arrow-right")
                                    .absolute()
                                    .right(px(6.0))
                                    .top(arrow_top)
                                    .w(t.s(36.0))
                                    .h(t.s(36.0))
                                    .rounded_full()
                                    .bg(rgba(0x111218e6))
                                    .border_1()
                                    .border_color(rgba(0xffffff38))
                                    .shadow(t.popover_shadow())
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.bg(btn_hover_bg).border_color(btn_hover_border)
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|_, _, _, cx| {
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.dismiss_hover_stage_if_unpinned(cx);
                                        this.detail_similar_scroll
                                            .scroll_x_by(-RAIL_ARROW_STEP_PX);
                                        this.note_scroll_activity();
                                        cx.notify();
                                    }))
                                    .child(icon_chevron(t.s(14.0), t.text_primary, true)),
                            )
                        })
                        .into_any_element()
                }),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{
        clean_synopsis_display, collect_hero_micro_badges, compute_episode_grid_metrics,
        compute_episode_virtual_window, episode_watch_state, format_hero_smart_pick_spec,
        format_stream_avail_summary, format_stream_right_stack, format_stream_right_stack_parts,
        format_stream_smart_meta_parts, format_stream_tech_headline, resolve_hero_download_state,
        speed_tier_dot_color, EpisodeWatchState, HeroDownloadUiState,
        EPISODES_VIRTUAL_OVERSCAN_ROWS,
    };
    use crate::api::stremio::RawAddonStream;
    use crate::core::config::{ThemeId, UiScale};
    use crate::core::downloads::{DownloadItem, DownloadLiveMetrics, DownloadStatus};
    use crate::core::library::{episode_key, LibraryEntry};
    use crate::core::stream_ranker::{
        RankedStream, Resolution, ScoreBreakdown, ScoreTier, SourceType, SpeedTier, StreamMetadata,
    };
    use crate::core::translate::decode_html_entities;
    use crate::ui::theme::ThemeTokens;
    use chrono::Utc;

    fn sample_series_entry() -> LibraryEntry {
        LibraryEntry {
            id: "tt0903747".to_string(),
            media_type: "series".to_string(),
            title: "Breaking Bad".to_string(),
            poster: None,
            background: None,
            year: Some("2008".to_string()),
            imdb_rating: Some("9.5".to_string()),
            genres: Vec::new(),
            runtime_min: None,
            status: None,
            favorite: false,
            rating: None,
            collections: Vec::new(),
            last_episode: Some("S2 E4".to_string()),
            last_season: Some(2),
            last_episode_num: Some(4),
            resume_position_sec: 1260.0,
            duration_sec: 3000.0,
            updated_at: Utc::now(),
            in_stremio_library: false,
            stremio_temp: false,
            added_at: Utc::now(),
            last_watched_at: None,
            times_watched: 0,
            flagged_watched: false,
            time_watched_ms: 0,
            overall_time_watched_ms: 0,
            stremio_watched_bitfield: None,
            stremio_video_id: None,
            stremio_poster_shape: None,
            stremio_no_notif: false,
            synced_from_stremio: false,
            watched_episodes: std::collections::HashSet::new(),
            hidden_from_continue_at: None,
            bookmarks: Vec::new(),
        }
    }

    #[test]
    fn clean_synopsis_removes_cinemeta_mid_word_cut() {
        let raw = "Paul Atreides unites with the Fremen while on a warpath of revenge against the conspirators who destroyed his family. Facing a choice between the love of his life and the fate of the universe, he endeavors to prevent a terrible fu...";
        let cleaned = clean_synopsis_display(raw);
        assert!(cleaned.ends_with("terrible..."), "got: {cleaned}");
        assert!(!cleaned.contains("fu..."));
    }

    #[test]
    fn episode_watch_state_checks_watched_episodes_and_legacy_fallback_preserving_progress() {
        // Legacy entry without explicit watched_episodes
        let legacy = sample_series_entry();
        assert_eq!(
            episode_watch_state(2, 4, Some(&legacy)),
            EpisodeWatchState::Current {
                progress_ratio: 0.42
            }
        );
        assert_eq!(
            episode_watch_state(1, 8, Some(&legacy)),
            EpisodeWatchState::Watched
        );
        assert_eq!(
            episode_watch_state(2, 3, Some(&legacy)),
            EpisodeWatchState::Watched
        );
        assert_eq!(
            episode_watch_state(2, 5, Some(&legacy)),
            EpisodeWatchState::Unwatched
        );
        assert_eq!(
            episode_watch_state(3, 1, Some(&legacy)),
            EpisodeWatchState::Unwatched
        );
        assert_eq!(
            episode_watch_state(1, 1, None),
            EpisodeWatchState::Unwatched
        );

        // Explicit watched_episodes takes precedence while preserving in-progress current episode
        let mut explicit = sample_series_entry();
        explicit.watched_episodes.insert(episode_key(1, 1));
        explicit.watched_episodes.insert(episode_key(2, 6));
        assert_eq!(
            episode_watch_state(1, 1, Some(&explicit)),
            EpisodeWatchState::Watched
        );
        assert_eq!(
            episode_watch_state(2, 6, Some(&explicit)),
            EpisodeWatchState::Watched
        );
        assert_eq!(
            episode_watch_state(2, 3, Some(&explicit)),
            EpisodeWatchState::Unwatched
        );
        assert_eq!(
            episode_watch_state(2, 4, Some(&explicit)),
            EpisodeWatchState::Current {
                progress_ratio: 0.42
            }
        );

        // Explicitly marking the current in-progress episode as watched flips it to Watched
        explicit.watched_episodes.insert(episode_key(2, 4));
        assert_eq!(
            episode_watch_state(2, 4, Some(&explicit)),
            EpisodeWatchState::Watched
        );

        // Zeroed resume after unmarking current episode resolves cleanly to Unwatched
        let mut unmarked = sample_series_entry();
        unmarked.resume_position_sec = 0.0;
        assert_eq!(
            episode_watch_state(2, 4, Some(&unmarked)),
            EpisodeWatchState::Unwatched
        );
    }

    #[test]
    fn episode_grid_metrics_match_responsive_16_9_columns() {
        let t = ThemeTokens::from_config(ThemeId::Fusion, UiScale::Standard);
        let (cols_1440, w_1440, h_1440) = compute_episode_grid_metrics(1440.0, &t);
        assert_eq!(cols_1440, 3);
        assert!((h_1440.as_f32() / w_1440.as_f32() - 0.5625).abs() < 0.01);

        let (cols_1920, w_1920, h_1920) = compute_episode_grid_metrics(1920.0, &t);
        assert_eq!(cols_1920, 4);
        assert!((h_1920.as_f32() / w_1920.as_f32() - 0.5625).abs() < 0.01);
    }

    #[test]
    fn stream_formatting_is_monochrome_human_scannable_without_scores() {
        let meta = StreamMetadata {
            addon_name: "Torrentio".to_string(),
            release_title: "Show.S01E01.1080p.NF.WEB-DL.DDP5.1.H.265".to_string(),
            resolution: Resolution::Fhd1080,
            source: SourceType::WebDl,
            streaming_service: Some("NF".to_string()),
            audio_label: Some("DDP 5.1".to_string()),
            codec: Some("HEVC".to_string()),
            size_label: Some("1.1 GB".to_string()),
            seeders: Some(793),
            has_tr: true,
            ..Default::default()
        };

        assert_eq!(
            format_stream_tech_headline(&meta),
            "1080p · NF WEB-DL · DDP 5.1 · HEVC"
        );
        assert_eq!(
            format_stream_avail_summary(&meta),
            "1.1 GB · 793 kaynak · TR · Torrentio"
        );
        let (top, bottom) = format_stream_right_stack(&meta);
        assert_eq!(top, "1.1 GB");
        assert_eq!(bottom, "793 seed · TR");

        let cached_meta = StreamMetadata {
            is_cached: true,
            debrid_provider: Some("RD".to_string()),
            size_label: None,
            is_multi: true,
            ..Default::default()
        };
        let (c_top, c_bottom) = format_stream_right_stack(&cached_meta);
        assert_eq!(c_top, "RD+");
        assert_eq!(c_bottom, "Multi");
    }

    #[test]
    fn cached_credits_entities_decode_cleanly() {
        assert_eq!(decode_html_entities("Jun&apos;ya Enoki"), "Jun'ya Enoki");
    }

    #[test]
    fn speed_tier_surfaces_cleanly_without_duplicate_seeders() {
        let t = ThemeTokens::from_config(ThemeId::Fusion, UiScale::Standard);
        assert_eq!(speed_tier_dot_color(SpeedTier::InstantHttp, &t), Some(t.status_ok));
        assert_eq!(speed_tier_dot_color(SpeedTier::Jet, &t), Some(t.status_ok));
        assert!(speed_tier_dot_color(SpeedTier::Fast, &t).is_some());
        assert!(speed_tier_dot_color(SpeedTier::Moderate, &t).is_some());
        assert_eq!(speed_tier_dot_color(SpeedTier::Slow, &t), Some(t.status_warn));
        assert_eq!(speed_tier_dot_color(SpeedTier::Unknown, &t), None);

        let jet_meta = StreamMetadata {
            addon_name: "Torrentio".to_string(),
            resolution: Resolution::Fhd1080,
            source: SourceType::WebDl,
            size_label: Some("1.5 GB".to_string()),
            seeders: Some(793),
            has_tr: true,
            speed_tier: SpeedTier::Jet,
            ..Default::default()
        };
        assert_eq!(format_hero_smart_pick_spec(&jet_meta), "1080p · WEB-DL · 1.5 GB · TR");
        assert_eq!(
            format_stream_avail_summary(&jet_meta),
            "1.5 GB · Jet · 793 seed · TR · Torrentio"
        );
        let (sz, spd, tail) = format_stream_smart_meta_parts(&jet_meta);
        assert_eq!(sz.as_deref(), Some("1.5 GB"));
        assert_eq!(spd.as_deref(), Some("Jet · 793 seed"));
        assert_eq!(tail, "TR · Torrentio");

        let (r_top, r_spd, r_tail) = format_stream_right_stack_parts(&jet_meta);
        assert_eq!(r_top, "1.5 GB");
        assert_eq!(r_spd.as_deref(), Some("Jet · 793 seed"));
        assert_eq!(r_tail, "TR");

        let http_meta = StreamMetadata {
            addon_name: "WebStreamr".to_string(),
            resolution: Resolution::Fhd1080,
            source: SourceType::WebDl,
            speed_tier: SpeedTier::InstantHttp,
            ..Default::default()
        };
        assert_eq!(format_hero_smart_pick_spec(&http_meta), "1080p · WEB-DL");
        assert_eq!(
            format_stream_avail_summary(&http_meta),
            "Anında HTTP · WebStreamr"
        );
        let (h_top, h_spd, h_tail) = format_stream_right_stack_parts(&http_meta);
        assert_eq!(h_top, "");
        assert_eq!(h_spd.as_deref(), Some("Anında HTTP"));
        assert_eq!(h_tail, "");
    }

    #[test]
    fn hero_micro_badges_cap_at_three_with_certificate_and_max_tech() {
        let mk_ranked = |meta: StreamMetadata| RankedStream {
            index: 0,
            stream: RawAddonStream::default(),
            meta,
            score: 100,
            tier: ScoreTier::High,
            reasons: Vec::new(),
            breakdown: ScoreBreakdown::default(),
        };
        let streams = vec![
            mk_ranked(StreamMetadata {
                resolution: Resolution::Uhd4k,
                is_dv: true,
                is_hdr: true,
                is_atmos: true,
                ..Default::default()
            }),
            mk_ranked(StreamMetadata {
                resolution: Resolution::Fhd1080,
                ..Default::default()
            }),
        ];

        assert_eq!(
            collect_hero_micro_badges(Some("PG-13"), &streams),
            vec!["PG-13", "4K", "DV"]
        );
        assert_eq!(
            collect_hero_micro_badges(None, &streams),
            vec!["4K", "DV", "Atmos"]
        );
        assert_eq!(
            collect_hero_micro_badges(Some("TV-MA"), &[]),
            vec!["TV-MA"]
        );
    }

    #[test]
    fn hero_download_state_maps_idle_active_paused_completed_cleanly() {
        assert_eq!(resolve_hero_download_state(None, None), HeroDownloadUiState::Idle);

        let mut item = DownloadItem::default();
        item.id = "tt15239678".into();
        item.status = DownloadStatus::Downloading;
        item.total_bytes = Some(1000);
        let live = DownloadLiveMetrics::with_initial(420, Some(1000));
        assert_eq!(
            resolve_hero_download_state(Some(&item), Some(&live)),
            HeroDownloadUiState::Active {
                label: "%42 İndiriliyor".to_string()
            }
        );

        item.status = DownloadStatus::SubtitlePreparing;
        assert_eq!(
            resolve_hero_download_state(Some(&item), Some(&live)),
            HeroDownloadUiState::Active {
                label: "Altyazı...".to_string()
            }
        );

        item.status = DownloadStatus::Paused;
        item.downloaded_bytes = 420;
        assert_eq!(
            resolve_hero_download_state(Some(&item), None),
            HeroDownloadUiState::Paused { pct: 42 }
        );

        item.status = DownloadStatus::Completed;
        assert_eq!(
            resolve_hero_download_state(Some(&item), None),
            HeroDownloadUiState::Completed {
                download_id: "tt15239678".to_string()
            }
        );
    }

    #[test]
    fn episodes_virtual_window_mounts_only_visible_rows_for_300_episode_series() {
        // 300 episodes @ 3 columns = 100 rows, stride 300px, viewport 900px
        let top = compute_episode_virtual_window(
            300,
            3,
            0.0,
            900.0,
            300.0,
            EPISODES_VIRTUAL_OVERSCAN_ROWS,
        )
        .expect("window should exist");
        assert_eq!(top.first_row, 0);
        assert_eq!(top.last_row, 5); // 3 visible rows + 2 overscan
        assert_eq!(top.top_spacer_px, 0.0);
        assert!((top.bottom_spacer_px - 94.0 * 300.0).abs() < 0.01);

        // Mid-scroll to row 50 (15000px)
        let mid = compute_episode_virtual_window(
            300,
            3,
            15000.0,
            900.0,
            300.0,
            EPISODES_VIRTUAL_OVERSCAN_ROWS,
        )
        .expect("mid window should exist");
        assert_eq!(mid.first_row, 48);
        assert_eq!(mid.last_row, 55);
        assert!((mid.top_spacer_px - 48.0 * 300.0).abs() < 0.01);
        assert!((mid.bottom_spacer_px - 44.0 * 300.0).abs() < 0.01);
        // Only 8 rows (24 cards) mounted instead of all 100 rows (300 cards)!
        assert_eq!(mid.last_row - mid.first_row + 1, 8);
    }
}
