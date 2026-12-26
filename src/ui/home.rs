use gpui::{
    div, img, linear_color_stop, linear_gradient, prelude::*, px, rgb, rgba, AnyElement, Context,
    FontWeight, MouseButton, ObjectFit, ScrollEvent, SharedString,
};

use crate::api::stremio::{
    metahub_background_url, metahub_logo_url, DiscoverSort, DiscoverYearRange, MetaSummary,
};
use crate::app::{AetherApp, TASTE_RAIL_ID};
use crate::core::library::{LibraryEntry, LibraryFilterTab};
use crate::core::taste::TasteProfile;
use crate::core::translate::decode_html_entities;
use crate::ui::theme::ThemeTokens;
use crate::ui::{
    compute_responsive_grid_columns, compute_responsive_poster_card_size, format_runtime_tr,
    icon_arrow_right, icon_check, icon_chevron, icon_close, icon_film_reel, icon_fullscreen_mini,
    icon_play_solid, icon_plus, icon_speaker_mini, localize_genre_tr,
    render_cinema_poster_card_sized, render_recommendation_poster_card_sized,
    render_virtualized_horizontal_scroll_rail, sanitize_synopsis_source, truncate_words,
};

/// Appends a `#w=<width>` decode-time downscale hint to an image URL after stripping any
/// existing URL fragment so `1920x1080` backdrops decode at `512x288` (~176 MB RAM+VRAM saved).
fn with_width_hint(url: &str, width: u32) -> String {
    let base = url.split('#').next().unwrap_or(url).trim();
    if base.is_empty() {
        String::new()
    } else {
        format!("{base}#w={width}")
    }
}

/// Formats the inline undo-remove pill label shown in the `"İzlemeye Devam Et"` header.
fn format_undo_remove_continue_pill_label(title: &str) -> String {
    let clean = truncate_words(&decode_html_entities(title.trim()), 26);
    format!("Kaldırıldı: {clean} · Geri Al")
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct HomeVerticalWindow {
    first_idx: usize,
    last_idx: usize,
    top_spacer_px: f32,
    bottom_spacer_px: f32,
}

/// Computes which Home rails should be mounted vertically (with `overscan` rails above/below)
/// and exact top/bottom spacers so Frame-1 mounts only visible rails (~18-32 images instead of ~220!).
fn compute_home_vertical_window(
    scroll_y: f32,
    viewport_h: f32,
    hero_h: f32,
    top_pad: f32,
    gap: f32,
    section_heights: &[f32],
    overscan: usize,
) -> Option<HomeVerticalWindow> {
    if section_heights.is_empty() {
        return None;
    }
    let n = section_heights.len();
    let safe_scroll = if scroll_y.is_finite() {
        scroll_y.max(0.0)
    } else {
        0.0
    };
    let safe_vp = if viewport_h.is_finite() && viewport_h > 120.0 {
        viewport_h
    } else {
        900.0
    };
    let rails_origin_y = hero_h.max(0.0) + top_pad.max(0.0);
    let view_top = (safe_scroll - rails_origin_y).max(0.0);
    let view_bottom = (safe_scroll + safe_vp - rails_origin_y).max(0.0);

    let mut starts = Vec::with_capacity(n);
    let mut y = 0.0_f32;
    for (idx, &h) in section_heights.iter().enumerate() {
        starts.push(y);
        y += h.max(1.0);
        if idx + 1 < n {
            y += gap.max(0.0);
        }
    }
    let total_h = y;

    let mut first_vis = None;
    let mut last_vis = 0usize;
    for (idx, &h) in section_heights.iter().enumerate() {
        let s = starts[idx];
        let e = s + h.max(1.0);
        if e >= view_top && s <= view_bottom {
            if first_vis.is_none() {
                first_vis = Some(idx);
            }
            last_vis = idx;
        }
    }

    let (raw_first, raw_last) = match first_vis {
        Some(f) => (f, last_vis),
        None if view_bottom <= 0.0 => (0, 0),
        None => (n - 1, n - 1),
    };

    let first_idx = raw_first.saturating_sub(overscan).min(n - 1);
    let last_idx = raw_last.saturating_add(overscan).max(first_idx).min(n - 1);
    let top_spacer_px = starts[first_idx];
    let mounted_end = starts[last_idx] + section_heights[last_idx].max(1.0);
    let bottom_spacer_px = (total_h - mounted_end).max(0.0);

    Some(HomeVerticalWindow {
        first_idx,
        last_idx,
        top_spacer_px,
        bottom_spacer_px,
    })
}

#[derive(Clone, Copy)]
enum HomeRailKind {
    ContinueWatching,
    Taste,
    Top10Movies,
    Top10Series,
    StremioLibrary,
    ImdbTop,
    NewReleases,
    SciFiThriller,
    ActionAdventure,
    CrimeDrama,
    AnimationPicks,
}

/// Preserved constant for `app.rs` compatibility (the 12-pill genre strip has been removed from Home).
pub const QUICK_GENRES: &[(&str, &str)] = &[
    ("Tümü", "all"),
    ("Filmler", "movies"),
    ("Diziler", "series"),
    ("IMDb 8+", "imdb8"),
    ("Yeni Çıkanlar", "new"),
    ("Aksiyon", "Action"),
    ("Bilim Kurgu", "Sci-Fi"),
    ("Gerilim", "Thriller"),
    ("Suç", "Crime"),
    ("Dram", "Drama"),
    ("Komedi", "Comedy"),
    ("Animasyon", "Animation"),
];

#[derive(Clone)]
enum RailSeeAllTarget {
    Library(LibraryFilterTab),
    Discover {
        media_type: String,
        catalog_id: &'static str,
        genre: String,
        min_imdb: Option<f32>,
        year_range: DiscoverYearRange,
        sort: DiscoverSort,
        mood: Option<&'static str>,
    },
}

impl RailSeeAllTarget {
    fn discover(
        media_type: &str,
        catalog_id: &'static str,
        genre: &str,
        min_imdb: Option<f32>,
        year_range: DiscoverYearRange,
        sort: DiscoverSort,
        mood: Option<&'static str>,
    ) -> Self {
        Self::Discover {
            media_type: media_type.to_string(),
            catalog_id,
            genre: genre.to_string(),
            min_imdb,
            year_range,
            sort,
            mood,
        }
    }
}

/// Renders the Apple TV+ x Netflix Editorial `Ana Sayfa`:
/// 1. Dramatic 446px Full-Bleed Hero Billboard (`İncele`, `Fragman`, `Önizle`, `+`, subtle `< >` & dashes)
/// 2. ZERO 12-pill genre strip — flows straight from hero scrim into vertically + horizontally virtualized rails
/// 3. Luxury artwork-first cinema poster cards opening the full Movie/Series Detail page on click!
pub fn render_home(app: &AetherApp, t: &ThemeTokens, cx: &mut Context<AetherApp>) -> AnyElement {
    let continue_items = &app.cached_continue_watching_summaries;
    let stremio_lib_items = &app.cached_stremio_shelf_summaries;
    let top_rated_mixed = app.home_top_rated_mixed();
    let new_releases_mixed = app.home_new_releases_mixed();
    let has_continue_cards = !continue_items.is_empty();
    let show_continue_section = has_continue_cards || app.last_removed_continue.is_some();
    let show_taste_rail = app.taste_profile.is_some()
        && (!app.taste_recs.is_empty()
            || app.taste_recs_loading
            || app.last_dismissed_title.is_some());

    let hero_h_px = if app.viewport_width_px >= 1800.0 {
        t.s(480.0).as_f32()
    } else {
        t.s(446.0).as_f32()
    };
    let (_, poster_h) = compute_responsive_poster_card_size(app.viewport_width_px, t);
    let poster_rail_h = poster_h.as_f32() + (92.0 * t.factor).round();
    let continue_rail_h = if has_continue_cards {
        (158.0 * t.factor).round() + (92.0 * t.factor).round()
    } else {
        (64.0 * t.factor).round()
    };
    let taste_rail_h = if app.taste_recs.is_empty() && !app.taste_recs_loading {
        (74.0 * t.factor).round()
    } else {
        poster_rail_h
    };
    let rail_gap_px = t.s(34.0).as_f32();
    let top_pad_px = t.s(10.0).as_f32();

    let mut sections: Vec<(HomeRailKind, f32)> = Vec::with_capacity(11);
    if show_continue_section {
        sections.push((HomeRailKind::ContinueWatching, continue_rail_h));
    }
    if has_continue_cards && show_taste_rail {
        sections.push((HomeRailKind::Taste, taste_rail_h));
    }
    sections.push((HomeRailKind::Top10Movies, poster_rail_h));
    sections.push((HomeRailKind::Top10Series, poster_rail_h));
    if !has_continue_cards && show_taste_rail {
        sections.push((HomeRailKind::Taste, taste_rail_h));
    }
    if !stremio_lib_items.is_empty() {
        sections.push((HomeRailKind::StremioLibrary, poster_rail_h));
    }
    if !top_rated_mixed.is_empty() || app.home_loading {
        sections.push((HomeRailKind::ImdbTop, poster_rail_h));
    }
    if !new_releases_mixed.is_empty() || app.home_loading {
        sections.push((HomeRailKind::NewReleases, poster_rail_h));
    }
    if !app.home_bundle.scifi_thriller.is_empty() {
        sections.push((HomeRailKind::SciFiThriller, poster_rail_h));
    }
    if !app.home_bundle.action_adventure.is_empty() {
        sections.push((HomeRailKind::ActionAdventure, poster_rail_h));
    }
    if !app.home_bundle.crime_drama.is_empty() {
        sections.push((HomeRailKind::CrimeDrama, poster_rail_h));
    }
    if !app.home_bundle.animation_picks.is_empty() {
        sections.push((HomeRailKind::AnimationPicks, poster_rail_h));
    }

    let handle = app.home_scroll.handle();
    let scroll_y = (-handle.offset().y.as_f32()).max(0.0);
    let handle_vp_h = handle.bounds().size.height.as_f32();
    let viewport_h = if handle_vp_h.is_finite() && handle_vp_h > 64.0 {
        handle_vp_h
    } else if app.viewport_height_px.is_finite() && app.viewport_height_px > 200.0 {
        app.viewport_height_px
    } else {
        900.0
    };
    let section_heights: Vec<f32> = sections.iter().map(|(_, h)| *h).collect();
    let vwin = compute_home_vertical_window(
        scroll_y,
        viewport_h,
        hero_h_px,
        top_pad_px,
        rail_gap_px,
        &section_heights,
        1,
    );

    let mut rails_col = div()
        .flex()
        .flex_col()
        .px(t.s(28.0))
        .pt(px(top_pad_px));

    if let Some(win) = vwin {
        if win.top_spacer_px > 0.5 {
            rails_col = rails_col.child(
                div()
                    .w_full()
                    .h(px(win.top_spacer_px))
                    .flex_shrink_0(),
            );
        }
        for idx in win.first_idx..=win.last_idx {
            let (kind, _) = sections[idx];
            let rail_el = match kind {
                HomeRailKind::ContinueWatching => {
                    render_continue_row(app, continue_items, t, cx)
                }
                HomeRailKind::Taste => {
                    if let Some(profile) = app.taste_profile.as_ref() {
                        render_taste_row(app, profile, t, cx)
                    } else {
                        div().into_any_element()
                    }
                }
                HomeRailKind::Top10Movies => render_top10_numbered_row(
                    "row-top10-movies",
                    "Top 10 Trend Filmler",
                    &app.home_bundle.trending_movies,
                    app.home_loading,
                    RailSeeAllTarget::discover(
                        "movie",
                        "top",
                        "",
                        None,
                        DiscoverYearRange::All,
                        DiscoverSort::Recommended,
                        None,
                    ),
                    app,
                    t,
                    cx,
                ),
                HomeRailKind::Top10Series => render_top10_numbered_row(
                    "row-top10-series",
                    "Top 10 Popüler Diziler",
                    &app.home_bundle.popular_series,
                    app.home_loading,
                    RailSeeAllTarget::discover(
                        "series",
                        "top",
                        "",
                        None,
                        DiscoverYearRange::All,
                        DiscoverSort::Recommended,
                        None,
                    ),
                    app,
                    t,
                    cx,
                ),
                HomeRailKind::StremioLibrary => {
                    render_stremio_library_row(app, stremio_lib_items, t, cx)
                }
                HomeRailKind::ImdbTop => render_poster_row(
                    "row-imdb-top",
                    "IMDb Başyapıtlar",
                    top_rated_mixed,
                    app.home_loading,
                    RailSeeAllTarget::discover(
                        "movie",
                        "imdbRating",
                        "",
                        Some(8.0),
                        DiscoverYearRange::All,
                        DiscoverSort::ImdbDesc,
                        None,
                    ),
                    app,
                    t,
                    cx,
                ),
                HomeRailKind::NewReleases => render_poster_row(
                    "row-new-releases",
                    "Yeni Çıkanlar",
                    new_releases_mixed,
                    app.home_loading,
                    RailSeeAllTarget::discover(
                        "movie",
                        "year",
                        "",
                        None,
                        DiscoverYearRange::Recent2025_2026,
                        DiscoverSort::NewestDesc,
                        None,
                    ),
                    app,
                    t,
                    cx,
                ),
                HomeRailKind::SciFiThriller => render_poster_row(
                    "row-scifi-thriller",
                    "Bilim Kurgu & Gerilim",
                    &app.home_bundle.scifi_thriller,
                    false,
                    RailSeeAllTarget::discover(
                        "movie",
                        "top",
                        "Sci-Fi",
                        None,
                        DiscoverYearRange::All,
                        DiscoverSort::Recommended,
                        None,
                    ),
                    app,
                    t,
                    cx,
                ),
                HomeRailKind::ActionAdventure => render_poster_row(
                    "row-action-adv",
                    "Aksiyon & Macera",
                    &app.home_bundle.action_adventure,
                    false,
                    RailSeeAllTarget::discover(
                        "movie",
                        "top",
                        "Action",
                        None,
                        DiscoverYearRange::All,
                        DiscoverSort::Recommended,
                        None,
                    ),
                    app,
                    t,
                    cx,
                ),
                HomeRailKind::CrimeDrama => render_poster_row(
                    "row-crime-drama",
                    "Suç & Dram",
                    &app.home_bundle.crime_drama,
                    false,
                    RailSeeAllTarget::discover(
                        "series",
                        "top",
                        "Crime",
                        None,
                        DiscoverYearRange::All,
                        DiscoverSort::Recommended,
                        None,
                    ),
                    app,
                    t,
                    cx,
                ),
                HomeRailKind::AnimationPicks => render_poster_row(
                    "row-animation-picks",
                    "Animasyon & Fantastik",
                    &app.home_bundle.animation_picks,
                    false,
                    RailSeeAllTarget::discover(
                        "movie",
                        "top",
                        "Animation",
                        None,
                        DiscoverYearRange::All,
                        DiscoverSort::Recommended,
                        None,
                    ),
                    app,
                    t,
                    cx,
                ),
            };
            rails_col = rails_col.child(
                div()
                    .w_full()
                    .when(idx < win.last_idx, |wrap| wrap.mb(px(rail_gap_px)))
                    .child(rail_el),
            );
        }
        if win.bottom_spacer_px > 0.5 {
            rails_col = rails_col.child(
                div()
                    .w_full()
                    .h(px(win.bottom_spacer_px))
                    .flex_shrink_0(),
            );
        }
    }

    div()
        .id("home-scroll-root")
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        .track_scroll(app.home_scroll.handle())
        .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
            if this.home_scroll.on_vertical_wheel(ev) {
                this.dismiss_hover_stage_if_unpinned(cx);
                cx.stop_propagation();
                cx.notify();
            }
        }))
        .child(
            div()
                .flex()
                .flex_col()
                .w_full()
                .flex_shrink_0()
                .pb(t.s(64.0))
                // 1. Dramatic 446px Full-Bleed Hero Billboard
                .child(render_hero_billboard(app, t, cx))
                // 2. Vertically + Horizontally Virtualized Editorial Rails (zero pill strip above!)
                .child(rails_col)
                .when_some(app.home_error.as_ref(), |el, err| {
                    el.child(
                        div()
                            .mx(t.s(28.0))
                            .mt(t.s(20.0))
                            .p(t.s(14.0))
                            .rounded(t.card_radius())
                            .bg(t.status_err_bg)
                            .border_1()
                            .border_color(t.border_subtle)
                            .text_size(t.s(12.5))
                            .text_color(t.text_primary)
                            .child(format!("Katalog yüklenemedi: {err}")),
                    )
                }),
        )
        .into_any_element()
}

/// Dramatic Full-Bleed Apple TV+ x Netflix Hero Billboard with Detail-first `İncele`, `Fragman`, `Önizle`, `+`.
fn render_hero_billboard(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let hero_h = if app.viewport_width_px >= 1800.0 {
        t.s(480.0)
    } else {
        t.s(446.0)
    };
    let hero_copy_max_w = if app.viewport_width_px >= 1800.0 {
        t.s(680.0)
    } else {
        t.s(620.0)
    };
    let slides = app.hero_slides();

    if slides.is_empty() {
        return div()
            .w_full()
            .h(hero_h)
            .bg(t.bg_elevated)
            .flex()
            .items_end()
            .p(t.s(36.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(t.s(10.0))
                    .child(
                        div()
                            .text_size(t.s(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_muted)
                            .child("ÖNE ÇIKAN"),
                    )
                    .child(
                        div()
                            .text_size(t.s(34.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(t.text_primary)
                            .child(if app.home_loading {
                                "Sinema Kataloğu Yükleniyor..."
                            } else {
                                "AetherPlayer"
                            }),
                    )
                    .when(!app.home_loading, |el| {
                        let cta_hover = t.cta_bg_hover;
                        el.child(
                            div().pt(t.s(6.0)).child(
                                div()
                                    .id("hero-retry-catalog")
                                    .h(t.s(38.0))
                                    .px(t.s(20.0))
                                    .rounded(t.pill_radius())
                                    .bg(t.cta_bg)
                                    .text_color(t.cta_text)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(t.s(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(cta_hover))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.load_home_catalog(cx);
                                    }))
                                    .child("Kataloğu Yenile"),
                            ),
                        )
                    }),
            )
            .into_any_element();
    }

    let slide_count = slides.len();
    let active_idx = app.hero_slide_index % slide_count;
    let hero = &slides[active_idx];

    let bg_url = hero
        .background
        .clone()
        .or_else(|| metahub_background_url(&hero.id))
        .or_else(|| hero.poster.clone());
    let logo_url = hero
        .logo
        .clone()
        .filter(|u| !u.trim().is_empty())
        .or_else(|| metahub_logo_url(&hero.id));
    let decoded_title = decode_html_entities(&hero.name);

    let mut facts: Vec<String> = Vec::new();
    facts.push(if hero.media_type == "series" {
        "Dizi".to_string()
    } else {
        "Film".to_string()
    });
    if let Some(ref y) = hero.release_info {
        if !y.trim().is_empty() {
            facts.push(y.trim().to_string());
        }
    }
    if let Some(ref rt) = hero.runtime {
        let formatted = format_runtime_tr(rt);
        if !formatted.is_empty() {
            facts.push(formatted);
        }
    }
    if let Some(ref imdb) = hero.imdb_rating {
        if !imdb.trim().is_empty() {
            facts.push(format!("IMDb {}", imdb.trim()));
        }
    }
    for g in hero.genres.iter().take(2) {
        facts.push(localize_genre_tr(g).to_string());
    }
    let facts_line = facts.join(" · ");
    let raw_synopsis = hero
        .description
        .as_deref()
        .map(sanitize_synopsis_source)
        .filter(|s| !s.is_empty());
    let synopsis = match raw_synopsis.as_deref() {
        Some(raw) => truncate_words(&app.display_text_tr(raw), 245),
        None => "Yüksek kaliteli kaynaklar ve anında fragman önizlemesi hazır.".to_string(),
    };

    let hero_preview_key = format!("hero:{}", hero.id);
    let hero_live_frame = app.active_preview_frame_for(&hero_preview_key).cloned();
    let hero_has_video = hero_live_frame.is_some();
    let hero_preview_active = app.is_preview_active_for(&hero_preview_key);
    let hero_preview_loading = app.is_preview_loading_for(&hero_preview_key);
    let hero_preview_muted = app.is_preview_muted();
    let hero_for_hover = hero.clone();

    let hero_detail_id = hero.id.clone();
    let hero_detail_type = hero.media_type.clone();
    let hero_trailer_id = hero.id.clone();
    let hero_trailer_type = hero.media_type.clone();
    let hero_trailer_title = hero.name.clone();
    let hero_trailer_yt = app
        .home_bundle
        .hero_slides
        .iter()
        .find(|d| d.id == hero.id)
        .and_then(|d| d.trailer_yt_id.clone());
    let hero_fs_id = hero.id.clone();
    let hero_fs_type = hero.media_type.clone();
    let hero_fs_title = hero.name.clone();
    let hero_fs_yt = hero_trailer_yt.clone();
    let hero_preview_id = hero.id.clone();
    let hero_preview_type = hero.media_type.clone();
    let hero_for_list = hero.clone();
    let in_library = app.is_in_library(&hero.id);

    let bg_base = t.bg_base;
    let cta_hover = t.cta_bg_hover;
    let glass_hover = t.bg_surface_hover;
    let fallback_bg = t.bg_elevated;
    let text_primary = t.text_primary;

    let title_sz = t.s(42.0);
    let title_lh = t.s(46.0);
    let logo_element: AnyElement = if let Some(url) = logo_url {
        let loading_title = decoded_title.clone();
        let fallback_title = decoded_title.clone();
        img(url)
            .h(t.s(72.0))
            .max_w(t.s(440.0))
            .object_fit(ObjectFit::Contain)
            .with_loading(move || {
                div()
                    .text_size(title_sz)
                    .line_height(title_lh)
                    .font_weight(FontWeight::BOLD)
                    .text_color(text_primary)
                    .line_clamp(2)
                    .child(loading_title.clone())
                    .into_any_element()
            })
            .with_fallback(move || {
                div()
                    .text_size(title_sz)
                    .line_height(title_lh)
                    .font_weight(FontWeight::BOLD)
                    .text_color(text_primary)
                    .line_clamp(2)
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
            .line_clamp(2)
            .child(decoded_title)
            .into_any_element()
    };

    div()
        .id("home-hero-stage")
        .relative()
        .w_full()
        .h(hero_h)
        .overflow_hidden()
        .bg(t.bg_elevated)
        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
            this.on_home_hero_hover(*hovered, hero_for_hover.clone(), cx);
        }))
        // Full-bleed cinema backdrop photography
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
        // LIVE Full-Bleed Hover Trailer video layer directly inside the big 446px Hero Stage
        .when_some(hero_live_frame, |el, frame| {
            el.child(
                div().absolute().inset_0().child(
                    img(frame.image)
                        .size_full()
                        .object_fit(ObjectFit::Cover),
                ),
            )
        })
        // 3-Layer OLED Cinema Vignette (parity with `detail.rs`, leaving top-right art luminous)
        // Layer 1a + 1b: Smooth multi-stop bottom upward dissolve into `t.bg_base`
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
        // Layer 2: Deep left horizontal readability scrim (90 deg: 0.86 -> 0.0 at 58%)
        .child(
            div().absolute().inset_0().bg(linear_gradient(
                90.0,
                linear_color_stop(bg_base.alpha(0.86), 0.0),
                linear_color_stop(bg_base.alpha(0.0), 0.58),
            )),
        )
        // Layer 3: Subtle top atmospheric feather (60px: 0.48 -> 0.0)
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
        // Editorial Foreground Content + Quiet Bottom-Right Slide Nav
        .child(
            div()
                .relative()
                .size_full()
                .flex()
                .flex_row()
                .items_end()
                .justify_between()
                .px(t.s(28.0))
                .pb(t.s(30.0))
                .gap(t.s(24.0))
                .child(
                    div()
                        .w_full()
                        .max_w(hero_copy_max_w)
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(t.s(10.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(7.0))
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
                                        .text_color(t.text_secondary)
                                        .child(format!(
                                            "ÖNE ÇIKAN · {} / {}",
                                            active_idx + 1,
                                            slide_count
                                        )),
                                ),
                        )
                        .child(logo_element)
                        .child(
                            div()
                                .text_size(t.s(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_secondary)
                                .child(facts_line),
                        )
                        .child(
                            div()
                                .w_full()
                                .text_size(t.s(13.5))
                                .line_height(t.s(20.0))
                                .text_color(rgba(0xf5f5f7dc))
                                .child(synopsis),
                        )
                        // Action Row: Pure-white Detail-first İncele + Frosted Fragman + Önizle + Circular `+`
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(10.0))
                                .pt(t.s(8.0))
                                // Pure-white primary Detail CTA (NEVER auto-plays blindly!)
                                .child(
                                    div()
                                        .id("hero-detail-cta")
                                        .h(t.s(42.0))
                                        .px(t.s(24.0))
                                        .rounded(t.pill_radius())
                                        .bg(t.cta_bg)
                                        .text_color(t.cta_text)
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_center()
                                        .gap(t.s(7.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_size(t.s(13.5))
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(cta_hover))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_detail(
                                                hero_detail_type.clone(),
                                                hero_detail_id.clone(),
                                                cx,
                                            );
                                        }))
                                        .child("İncele")
                                        .child(icon_arrow_right(t.s(13.5), t.cta_text)),
                                )
                                // Frosted In-App Trailer CTA (`Fragman`)
                                .child(
                                    div()
                                        .id("hero-trailer-cta")
                                        .h(t.s(42.0))
                                        .px(t.s(18.0))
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
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_size(t.s(13.5))
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(glass_hover))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.play_trailer_by_id(
                                                hero_trailer_type.clone(),
                                                hero_trailer_id.clone(),
                                                hero_trailer_title.clone(),
                                                hero_trailer_yt.clone(),
                                                Some(window),
                                                cx,
                                            );
                                        }))
                                        .child(icon_film_reel(t.s(14.0), t.text_primary))
                                        .child(if app.trailer_loading {
                                            "Yükleniyor..."
                                        } else {
                                            "Fragman"
                                        }),
                                )
                                // Frosted Quick-Preview trigger (`Önizle`)
                                .child(
                                    div()
                                        .id("hero-preview-cta")
                                        .h(t.s(42.0))
                                        .px(t.s(18.0))
                                        .rounded(t.pill_radius())
                                        .bg(t.bg_glass)
                                        .border_1()
                                        .border_color(t.border_subtle)
                                        .text_color(t.text_primary)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_size(t.s(13.5))
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(glass_hover))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_quick_preview(
                                                hero_preview_type.clone(),
                                                hero_preview_id.clone(),
                                                cx,
                                            );
                                        }))
                                        .child("Önizle"),
                                )
                                // Minimal circular Watchlist toggle (`+` / check)
                                .child(
                                    div()
                                        .id("hero-watchlist-cta")
                                        .w(t.s(42.0))
                                        .h(t.s(42.0))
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
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.toggle_summary_in_library(&hero_for_list, cx);
                                        }))
                                        .child(if in_library {
                                            icon_check(t.s(15.0), t.status_ok)
                                        } else {
                                            icon_plus(t.s(15.0), t.text_primary)
                                        }),
                                ),
                        ),
                )
                // Quiet Bottom-Right Live Trailer Controls + Slide Nav & Progress Dashes
                .when(hero_preview_active || slide_count > 1, |el| {
                    el.child(
                        div()
                            .flex()
                            .flex_col()
                            .items_end()
                            .gap(t.s(12.0))
                            .flex_shrink_0()
                            // Floating inline trailer bar while hovering Hero
                            .when(hero_preview_active, |col| {
                                col.child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(t.s(7.0))
                                        .child(
                                            div()
                                                .h(t.s(30.0))
                                                .px(t.s(10.0))
                                                .rounded(t.pill_radius())
                                                .bg(rgba(0x09090cc8))
                                                .border_1()
                                                .border_color(rgba(0xffffff24))
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(6.0))
                                                .child(
                                                    div()
                                                        .w(px(5.5))
                                                        .h(px(5.5))
                                                        .rounded_full()
                                                        .bg(if hero_has_video {
                                                            t.accent
                                                        } else {
                                                            t.status_warn
                                                        }),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(t.s(10.5))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(rgb(0xf5f5f7))
                                                        .child(if hero_has_video {
                                                            "FRAGMAN"
                                                        } else if hero_preview_loading {
                                                            "FRAGMAN YÜKLENİYOR..."
                                                        } else {
                                                            "FRAGMAN"
                                                        }),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .id("hero-preview-mute")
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
                                                    this.toggle_preview_trailer_mute(cx);
                                                }))
                                                .child(icon_speaker_mini(
                                                    t.s(14.0),
                                                    rgb(0xf5f5f7),
                                                    hero_preview_muted,
                                                )),
                                        )
                                        .child(
                                            div()
                                                .id("hero-preview-fullscreen")
                                                .h(t.s(32.0))
                                                .px(t.s(12.0))
                                                .rounded(t.pill_radius())
                                                .bg(rgba(0x09090cd4))
                                                .border_1()
                                                .border_color(rgba(0xffffff28))
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(6.0))
                                                .cursor_pointer()
                                                .hover(move |s| s.bg(glass_hover))
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.handoff_preview_trailer_to_fullscreen(
                                                            hero_fs_type.clone(),
                                                            hero_fs_id.clone(),
                                                            hero_fs_title.clone(),
                                                            hero_fs_yt.clone(),
                                                            Some(window),
                                                            cx,
                                                        );
                                                    },
                                                ))
                                                .child(icon_fullscreen_mini(
                                                    t.s(12.0),
                                                    rgb(0xf5f5f7),
                                                ))
                                                .child(
                                                    div()
                                                        .text_size(t.s(11.0))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(rgb(0xf5f5f7))
                                                        .child("Tam Ekran"),
                                                ),
                                        ),
                                )
                            })
                            .when(slide_count > 1, |col| {
                                col.child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(t.s(8.0))
                                        .child(
                                            div()
                                                .id("hero-carousel-prev")
                                                .w(t.s(36.0))
                                                .h(t.s(36.0))
                                                .rounded_full()
                                                .bg(t.bg_glass)
                                                .border_1()
                                                .border_color(t.border_subtle)
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .hover(move |s| s.bg(glass_hover))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.prev_hero_slide(cx);
                                                }))
                                                .child(icon_chevron(
                                                    t.s(14.0),
                                                    t.text_primary,
                                                    false,
                                                )),
                                        )
                                        .child(
                                            div()
                                                .id("hero-carousel-next")
                                                .w(t.s(36.0))
                                                .h(t.s(36.0))
                                                .rounded_full()
                                                .bg(t.bg_glass)
                                                .border_1()
                                                .border_color(t.border_subtle)
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .hover(move |s| s.bg(glass_hover))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.next_hero_slide(cx);
                                                }))
                                                .child(icon_chevron(
                                                    t.s(14.0),
                                                    t.text_primary,
                                                    true,
                                                )),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.0))
                                        .children((0..slide_count).map(|idx| {
                                            let is_cur = idx == active_idx;
                                            div()
                                                .id(SharedString::from(format!("hero-dot-{idx}")))
                                                .w(if is_cur { px(22.0) } else { px(6.0) })
                                                .h(px(4.0))
                                                .rounded_full()
                                                .bg(if is_cur {
                                                    t.cta_bg
                                                } else {
                                                    rgba(0xffffff38)
                                                })
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.set_hero_slide(idx, cx);
                                                }))
                                        })),
                                )
                            }),
                    )
                }),
        )
        .into_any_element()
}

/// Calm editorial rail header with optional muted inline subtitle and borderless `Tümü >` link.
fn render_rail_header_with_subtitle(
    id_prefix: &'static str,
    title: &'static str,
    subtitle: Option<&str>,
    target: RailSeeAllTarget,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let text_primary = t.text_primary;
    div()
        .flex()
        .flex_row()
        .items_baseline()
        .justify_between()
        .gap(t.s(12.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_row()
                .items_baseline()
                .gap(t.s(10.0))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(t.s(18.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_primary)
                        .child(title),
                )
                .when_some(
                    subtitle.map(str::trim).filter(|s| !s.is_empty()),
                    |row, sub| {
                        row.child(
                            div()
                                .min_w_0()
                                .text_size(t.s(12.5))
                                .font_weight(FontWeight::NORMAL)
                                .text_color(t.text_muted)
                                .truncate()
                                .child(sub.to_string()),
                        )
                    },
                ),
        )
        .child(
            div()
                .id(SharedString::from(format!("{id_prefix}-see-all")))
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .py(px(2.0))
                .text_size(t.s(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text_muted)
                .cursor_pointer()
                .hover(move |s| s.text_color(text_primary))
                .on_click(cx.listener(move |this, _, _, cx| match &target {
                    RailSeeAllTarget::Library(tab) => this.open_library_tab(*tab, cx),
                    RailSeeAllTarget::Discover {
                        media_type,
                        catalog_id,
                        genre,
                        min_imdb,
                        year_range,
                        sort,
                        mood,
                    } => {
                        this.open_discover_preset(
                            media_type.clone(),
                            (*catalog_id).to_string(),
                            genre.clone(),
                            *min_imdb,
                            *year_range,
                            *sort,
                            mood.map(str::to_string),
                            cx,
                        );
                    }
                }))
                .child("Tümü")
                .child(icon_chevron(t.s(11.0), t.text_muted, true)),
        )
        .into_any_element()
}

fn render_rail_header(
    id_prefix: &'static str,
    title: &'static str,
    target: RailSeeAllTarget,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    render_rail_header_with_subtitle(id_prefix, title, None, target, t, cx)
}

/// Formats the inline undo-dismiss pill label shown in the `"Senin Zevkine Göre"` header.
fn format_undo_dismiss_pill_label(title: &str) -> String {
    let clean = truncate_words(&decode_html_entities(title.trim()), 28);
    format!("Gizlendi: {clean} · Geri Al")
}

/// Personalized 100% local `"Senin Zevkine Göre"` horizontal cinema poster rail routed via `TASTE_RAIL_ID`.
fn render_taste_row(
    app: &AetherApp,
    profile: &TasteProfile,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let (card_w, poster_h) = compute_responsive_poster_card_size(app.viewport_width_px, t);
    let visible_cols = compute_responsive_grid_columns(app.viewport_width_px, t);
    let arrow_top = px(((poster_h.as_f32() - t.s(36.0).as_f32()) * 0.5).max(80.0));
    let top_genre = profile.top_genres.first().cloned().unwrap_or_default();
    let media_type = match profile.media_type.as_str() {
        "movie" => "movie",
        "series" => "series",
        _ => "all",
    };
    let text_primary = t.text_primary;
    let control_hover = t.bg_control_hover;
    let border_strong = t.border_strong;
    let see_all_target = RailSeeAllTarget::discover(
        media_type,
        "top",
        &top_genre,
        None,
        DiscoverYearRange::All,
        DiscoverSort::Recommended,
        None,
    );

    let header = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x(t.s(12.0))
        .gap_y(t.s(6.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_row()
                .items_baseline()
                .gap(t.s(10.0))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(t.s(18.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_primary)
                        .child("Senin Zevkine Göre"),
                )
                .when(!profile.subtitle_tr.trim().is_empty(), |row| {
                    row.child(
                        div()
                            .min_w_0()
                            .text_size(t.s(12.5))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(t.text_muted)
                            .truncate()
                            .child(profile.subtitle_tr.clone()),
                    )
                }),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(12.0))
                .when_some(app.last_dismissed_title.as_ref(), |row, (_, title)| {
                    let pill_label = format_undo_dismiss_pill_label(title);
                    row.child(
                        div()
                            .id("taste-undo-dismiss-pill")
                            .h(t.s(26.0))
                            .px(t.s(10.0))
                            .rounded(t.pill_radius())
                            .bg(rgba(0xffffff0d))
                            .border_1()
                            .border_color(t.border_subtle)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(t.s(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_secondary)
                            .cursor_pointer()
                            .hover(move |s| {
                                s.bg(control_hover)
                                    .border_color(border_strong)
                                    .text_color(text_primary)
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.undo_last_dismiss(cx);
                            }))
                            .child(pill_label),
                    )
                })
                .child(
                    div()
                        .id(SharedString::from(format!("{TASTE_RAIL_ID}-see-all")))
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .py(px(2.0))
                        .text_size(t.s(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text_muted)
                        .cursor_pointer()
                        .hover(move |s| s.text_color(text_primary))
                        .on_click(cx.listener(move |this, _, _, cx| match &see_all_target {
                            RailSeeAllTarget::Library(tab) => this.open_library_tab(*tab, cx),
                            RailSeeAllTarget::Discover {
                                media_type,
                                catalog_id,
                                genre,
                                min_imdb,
                                year_range,
                                sort,
                                mood,
                            } => {
                                this.open_discover_preset(
                                    media_type.clone(),
                                    (*catalog_id).to_string(),
                                    genre.clone(),
                                    *min_imdb,
                                    *year_range,
                                    *sort,
                                    mood.map(str::to_string),
                                    cx,
                                );
                            }
                        }))
                        .child("Tümü")
                        .child(icon_chevron(t.s(11.0), t.text_muted, true)),
                ),
        );

    div()
        .flex()
        .flex_col()
        .gap(t.s(12.0))
        .child(header)
        .child(if app.taste_recs_loading && app.taste_recs.is_empty() {
            render_skeleton_row_responsive(app.viewport_width_px, t)
        } else if app.taste_recs.is_empty() {
            div()
                .py(t.s(14.0))
                .text_size(t.s(12.5))
                .text_color(t.text_muted)
                .child("Tüm öneriler gizlendi — dilersen yukarıdan son gizlediğin yapımı geri alabilirsin.")
                .into_any_element()
        } else {
            let count = app.taste_recs.len().min(24);
            let recs = &app.taste_recs[..count];
            render_virtualized_horizontal_scroll_rail(
                TASTE_RAIL_ID,
                count,
                visible_cols,
                card_w,
                t.s(16.0),
                arrow_top,
                app,
                t,
                cx,
                |idx, cx| {
                    let item = &recs[idx];
                    let prog = app
                        .library
                        .get(&item.id)
                        .map(|e| e.progress_ratio())
                        .filter(|&r| r > 0.02 && r < 0.96);
                    render_recommendation_poster_card_sized(
                        &format!("{TASTE_RAIL_ID}-{idx}-{}", item.id),
                        item,
                        prog,
                        None,
                        card_w,
                        poster_h,
                        t,
                        cx,
                    )
                },
            )
        })
        .into_any_element()
}

/// Formats remaining playback duration cleanly for "İzlemeye Devam Et" cards:
/// - Series with known duration: `"S1 E4 · 18 dk kaldı"` (or `"S1 E4 · <1 dk kaldı"` near end)
/// - Movie with known duration: `"42 dk kaldı"` (or `"1 sa 15 dk kaldı"`, `"<1 dk kaldı"`)
/// - Fallback when duration is unknown: percentage (`"S1 E4 · %42"`, `"2024 · %42"`, or `"%42"`).
#[cfg_attr(not(test), allow(dead_code))]
fn format_continue_watching_subtitle(entry: &LibraryEntry) -> String {
    let ep_tag = entry
        .last_episode
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| match (entry.last_season, entry.last_episode_num) {
            (Some(s), Some(e)) => Some(format!("S{s} E{e}")),
            _ => None,
        });

    let has_known_duration = entry.duration_sec > 60.0 && entry.resume_position_sec > 0.0;
    let time_or_pct = if has_known_duration {
        let remaining_sec = (entry.duration_sec - entry.resume_position_sec).max(0.0);
        if remaining_sec < 60.0 {
            "<1 dk kaldı".to_string()
        } else {
            let mins = (remaining_sec / 60.0).round() as u64;
            format!("{} kaldı", format_runtime_tr(&format!("{mins} min")))
        }
    } else {
        let progress = entry.progress_ratio().max(0.06);
        format!("%{}", (progress * 100.0).round() as u32)
    };

    match ep_tag {
        Some(ep) => format!("{ep} · {time_or_pct}"),
        None if has_known_duration => time_or_pct,
        None => match entry.year.as_deref().map(str::trim).filter(|y| !y.is_empty()) {
            Some(y) => format!("{y} · {time_or_pct}"),
            None => time_or_pct,
        },
    }
}

/// Rail 1: Clean 16:9 widescreen "İzlemeye Devam Et" virtualized rail with `#w=512` downscale hint,
/// Netflix hover-only top-right `×` remove button, and inline `"Kaldırıldı: ... · Geri Al"` undo pill.
fn render_continue_row(
    app: &AetherApp,
    items: &[(MetaSummary, f32, Option<String>)],
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let card_w = t.s(280.0);
    let img_h = t.s(158.0);
    let text_primary = t.text_primary;
    let control_hover = t.bg_control_hover;
    let border_strong = t.border_strong;

    let header = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x(t.s(12.0))
        .gap_y(t.s(6.0))
        .child(
            div()
                .flex_shrink_0()
                .text_size(t.s(18.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.text_primary)
                .child("İzlemeye Devam Et"),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(12.0))
                .when_some(app.last_removed_continue.as_ref(), |row, (_, title, _)| {
                    let pill_label = format_undo_remove_continue_pill_label(title);
                    row.child(
                        div()
                            .id("cw-undo-remove-pill")
                            .h(t.s(26.0))
                            .px(t.s(10.0))
                            .rounded(t.pill_radius())
                            .bg(rgba(0xffffff0d))
                            .border_1()
                            .border_color(t.border_subtle)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(t.s(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_secondary)
                            .cursor_pointer()
                            .hover(move |s| {
                                s.bg(control_hover)
                                    .border_color(border_strong)
                                    .text_color(text_primary)
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.undo_remove_from_continue_watching(cx);
                            }))
                            .child(pill_label),
                    )
                })
                .child(
                    div()
                        .id("row-continue-see-all")
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .py(px(2.0))
                        .text_size(t.s(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text_muted)
                        .cursor_pointer()
                        .hover(move |s| s.text_color(text_primary))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_library_tab(LibraryFilterTab::ContinueWatching, cx);
                        }))
                        .child("Tümü")
                        .child(icon_chevron(t.s(11.0), t.text_muted, true)),
                ),
        );

    div()
        .flex()
        .flex_col()
        .gap(t.s(12.0))
        .child(header)
        .child(if items.is_empty() {
            div()
                .py(t.s(8.0))
                .text_size(t.s(12.5))
                .text_color(t.text_muted)
                .child("Devam et listen boş — dilersen yukarıdan kaldırdığın yapımı geri alabilirsin.")
                .into_any_element()
        } else {
            render_virtualized_horizontal_scroll_rail(
                "row-continue-watching",
                items.len(),
                3,
                card_w,
                t.s(16.0),
                t.s(61.0),
                app,
                t,
                cx,
                |idx, cx| {
                    let (summary, progress, sub_opt) = &items[idx];
                    let id = summary.id.clone();
                    let media_type = summary.media_type.clone();
                    let raw_art = summary
                        .background
                        .clone()
                        .or_else(|| metahub_background_url(&summary.id))
                        .or_else(|| summary.poster.clone());
                    let art_url = raw_art
                        .as_deref()
                        .map(|u| with_width_hint(u, 512))
                        .filter(|s| !s.is_empty());
                    let progress = (*progress).max(0.06);
                    let sub_label = sub_opt
                        .clone()
                        .unwrap_or_else(|| format!("%{}", (progress * 100.0).round() as u32));
                    let fallback_bg = t.bg_elevated;
                    let title_copy = decode_html_entities(&summary.name);
                    let rm_id = summary.id.clone();
                    let rm_title = title_copy.clone();
                    let resume_item = summary.clone();
                    let play_btn_id = SharedString::from(format!("cw-play-{}", summary.id));
                    let remove_btn_id = SharedString::from(format!("cw-remove-{}", summary.id));

                    div()
                        .id(SharedString::from(format!("cw-card-{}", summary.id)))
                        .group("cw-card")
                        .flex_shrink_0()
                        .w(card_w)
                        .flex()
                        .flex_col()
                        .gap(t.s(8.0))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.should_suppress_rail_click() {
                                return;
                            }
                            this.close_hover_stage(cx);
                            this.open_detail(media_type.clone(), id.clone(), cx);
                        }))
                        .child(
                            div()
                                .relative()
                                .w_full()
                                .h(img_h)
                                .rounded(t.card_radius())
                                .bg(t.bg_elevated)
                                .border_1()
                                .border_color(rgba(0x00000000))
                                .overflow_hidden()
                                .shadow(t.card_shadow())
                                .group_hover("cw-card", |s| s.border_color(rgba(0xffffff3d)))
                                .when_some(art_url, |el, url| {
                                    el.child(
                                        img(url)
                                            .size_full()
                                            .object_fit(ObjectFit::Cover)
                                            .with_loading(move || {
                                                div().size_full().bg(fallback_bg).into_any_element()
                                            })
                                            .with_fallback(move || {
                                                div().size_full().bg(fallback_bg).into_any_element()
                                            }),
                                    )
                                })
                                .child(
                                    div().absolute().inset_0().bg(linear_gradient(
                                        180.0,
                                        linear_color_stop(rgba(0x00000000), 0.50),
                                        linear_color_stop(rgba(0x09090cc4), 1.0),
                                    )),
                                )
                                // Hover-only top-right 28x28 circular "Devam Et'ten Kaldır" (`×`) button
                                .child(
                                    div()
                                        .id(remove_btn_id)
                                        .absolute()
                                        .right(px(8.0))
                                        .top(px(8.0))
                                        .w(t.s(28.0))
                                        .h(t.s(28.0))
                                        .rounded_full()
                                        .bg(rgba(0x09090cd9))
                                        .border_1()
                                        .border_color(rgba(0xffffff28))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .opacity(0.0)
                                        .group_hover("cw-card", |s| s.opacity(1.0))
                                        .hover(|s| {
                                            s.bg(rgba(0x1b1d26f5)).border_color(rgba(0xffffff66))
                                        })
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|_, _, _, cx| {
                                                cx.stop_propagation();
                                            }),
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            if this.should_suppress_rail_click() {
                                                return;
                                            }
                                            this.remove_from_continue_watching_action(
                                                &rm_id, &rm_title, cx,
                                            );
                                        }))
                                        .child(icon_close(t.s(11.0), rgba(0xf5f5f7f0))),
                                )
                                // Interactive 1-click resume circular Play badge (stops propagation so card body still opens Detail!)
                                .child(
                                    div()
                                        .id(play_btn_id)
                                        .absolute()
                                        .left(px(12.0))
                                        .bottom(px(12.0))
                                        .w(t.s(36.0))
                                        .h(t.s(36.0))
                                        .rounded_full()
                                        .bg(rgba(0x0b0c12c4))
                                        .border_1()
                                        .border_color(rgba(0xffffff38))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .pl(px(1.5))
                                        .cursor_pointer()
                                        .hover(|s| {
                                            s.bg(rgba(0x1b1e2af2)).border_color(rgba(0xffffff88))
                                        })
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|_, _, _, cx| {
                                                cx.stop_propagation();
                                            }),
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            if this.should_suppress_rail_click() {
                                                return;
                                            }
                                            this.close_hover_stage(cx);
                                            this.resume_continue_watching_item(&resume_item, cx);
                                        }))
                                        .child(icon_play_solid(t.s(12.0), rgba(0xf5f5f7f5))),
                                )
                                // Crisp 3px progress bar flush at artwork bottom
                                .child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .right_0()
                                        .bottom_0()
                                        .h(px(3.0))
                                        .bg(rgba(0xffffff28))
                                        .child(
                                            div()
                                                .h_full()
                                                .w(gpui::relative(progress))
                                                .bg(t.accent),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .px(px(2.0))
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(t.s(13.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_primary)
                                        .truncate()
                                        .child(title_copy),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(11.5))
                                        .text_color(t.text_muted)
                                        .truncate()
                                        .child(sub_label),
                                ),
                        )
                        .into_any_element()
                },
            )
        })
        .into_any_element()
}

/// Synced Stremio Library virtualized horizontal rail reading cached `MetaSummary` directly.
fn render_stremio_library_row(
    app: &AetherApp,
    items: &[MetaSummary],
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let (card_w, poster_h) = compute_responsive_poster_card_size(app.viewport_width_px, t);
    let visible_cols = compute_responsive_grid_columns(app.viewport_width_px, t);
    let arrow_top = px(((poster_h.as_f32() - t.s(36.0).as_f32()) * 0.5).max(80.0));

    div()
        .flex()
        .flex_col()
        .gap(t.s(12.0))
        .child(render_rail_header(
            "row-stremio-lib",
            "Stremio Kütüphanem",
            RailSeeAllTarget::Library(LibraryFilterTab::StremioLibrary),
            t,
            cx,
        ))
        .child(render_virtualized_horizontal_scroll_rail(
            "row-stremio-lib",
            items.len(),
            visible_cols,
            card_w,
            t.s(16.0),
            arrow_top,
            app,
            t,
            cx,
            |idx, cx| {
                let item = &items[idx];
                let prog = app
                    .library
                    .get(&item.id)
                    .map(|e| e.progress_ratio())
                    .filter(|&r| r > 0.02 && r < 0.96);
                render_cinema_poster_card_sized(
                    &format!("stremio-lib-row-{idx}-{}", item.id),
                    item,
                    prog,
                    None,
                    card_w,
                    poster_h,
                    t,
                    cx,
                )
            },
        ))
        .into_any_element()
}

/// Netflix-style bold editorial numbered Top 10 virtualized rail (`1`..`10`) with 120fps `<` / `>` arrows,
/// click-and-drag panning, and Shift+Wheel / horizontal wheel smooth gliding.
#[allow(clippy::too_many_arguments)]
fn render_top10_numbered_row(
    row_id: &'static str,
    title: &'static str,
    items: &[MetaSummary],
    loading: bool,
    see_all: RailSeeAllTarget,
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let (card_w, poster_h) = compute_responsive_poster_card_size(app.viewport_width_px, t);
    let visible_cols = compute_responsive_grid_columns(app.viewport_width_px, t)
        .saturating_sub(1)
        .max(3);
    let arrow_top = px(((poster_h.as_f32() - t.s(36.0).as_f32()) * 0.5).max(80.0));
    let item_stride_w = px(card_w.as_f32() + t.s(40.0).as_f32());

    div()
        .flex()
        .flex_col()
        .gap(t.s(12.0))
        .child(render_rail_header(row_id, title, see_all, t, cx))
        .child(if loading && items.is_empty() {
            render_skeleton_row_responsive(app.viewport_width_px, t)
        } else {
            let count = items.len().min(10);
            let slice = &items[..count];
            render_virtualized_horizontal_scroll_rail(
                row_id,
                count,
                visible_cols,
                item_stride_w,
                t.s(16.0),
                arrow_top,
                app,
                t,
                cx,
                |idx, cx| {
                    let item = &slice[idx];
                    let rank = idx + 1;
                    let prog = app
                        .library
                        .get(&item.id)
                        .map(|e| e.progress_ratio())
                        .filter(|&r| r > 0.02 && r < 0.96);
                    let num_w = if rank >= 10 { t.s(58.0) } else { t.s(38.0) };

                    div()
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_end()
                        .child(
                            div()
                                .w(num_w)
                                .pb(t.s(40.0))
                                .flex()
                                .items_end()
                                .justify_end()
                                .pr(px(3.0))
                                .child(
                                    div()
                                        .text_size(if rank >= 10 {
                                            t.s(50.0)
                                        } else {
                                            t.s(68.0)
                                        })
                                        .line_height(if rank >= 10 {
                                            t.s(50.0)
                                        } else {
                                            t.s(64.0)
                                        })
                                        .font_weight(FontWeight::BLACK)
                                        .text_color(rgba(0xf5f5f744))
                                        .child(rank.to_string()),
                                ),
                        )
                        .child(render_cinema_poster_card_sized(
                            &format!("{row_id}-{rank}-{}", item.id),
                            item,
                            prog,
                            None,
                            card_w,
                            poster_h,
                            t,
                            cx,
                        ))
                        .into_any_element()
                },
            )
        })
        .into_any_element()
}

/// Clean virtualized horizontal mouse-scrollable 2:3 cinema poster rail with 120fps `<` / `>` arrows & drag.
#[allow(clippy::too_many_arguments)]
fn render_poster_row(
    row_id: &'static str,
    title: &'static str,
    items: &[MetaSummary],
    loading: bool,
    see_all: RailSeeAllTarget,
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let (card_w, poster_h) = compute_responsive_poster_card_size(app.viewport_width_px, t);
    let visible_cols = compute_responsive_grid_columns(app.viewport_width_px, t);
    let arrow_top = px(((poster_h.as_f32() - t.s(36.0).as_f32()) * 0.5).max(80.0));

    div()
        .flex()
        .flex_col()
        .gap(t.s(12.0))
        .child(render_rail_header(row_id, title, see_all, t, cx))
        .child(if loading && items.is_empty() {
            render_skeleton_row_responsive(app.viewport_width_px, t)
        } else {
            let count = items.len().min(24);
            let slice = &items[..count];
            render_virtualized_horizontal_scroll_rail(
                row_id,
                count,
                visible_cols,
                card_w,
                t.s(16.0),
                arrow_top,
                app,
                t,
                cx,
                |idx, cx| {
                    let item = &slice[idx];
                    let prog = app
                        .library
                        .get(&item.id)
                        .map(|e| e.progress_ratio())
                        .filter(|&r| r > 0.02 && r < 0.96);
                    render_cinema_poster_card_sized(
                        &format!("{row_id}-{idx}-{}", item.id),
                        item,
                        prog,
                        None,
                        card_w,
                        poster_h,
                        t,
                        cx,
                    )
                },
            )
        })
        .into_any_element()
}

pub fn render_skeleton_row_responsive(viewport_w: f32, t: &ThemeTokens) -> AnyElement {
    let (card_w, poster_h) = compute_responsive_poster_card_size(viewport_w, t);
    let cols = compute_responsive_grid_columns(viewport_w, t);
    div()
        .flex()
        .flex_row()
        .gap(t.s(16.0))
        .overflow_hidden()
        .children((0..cols).map(|_| {
            div()
                .flex_shrink_0()
                .w(card_w)
                .flex()
                .flex_col()
                .gap(t.s(8.0))
                .child(
                    div()
                        .w(card_w)
                        .h(poster_h)
                        .rounded(t.card_radius())
                        .bg(t.bg_elevated),
                )
                .child(
                    div()
                        .w(t.s(124.0))
                        .h(px(11.0))
                        .rounded(px(4.0))
                        .bg(t.bg_surface),
                )
        }))
        .into_any_element()
}

#[allow(dead_code)]
pub fn render_skeleton_row(t: &ThemeTokens) -> AnyElement {
    render_skeleton_row_responsive(1440.0, t)
}

#[cfg(test)]
mod tests {
    use super::{
        compute_home_vertical_window, format_continue_watching_subtitle,
        format_undo_dismiss_pill_label, format_undo_remove_continue_pill_label, with_width_hint,
    };
    use crate::core::library::LibraryEntry;
    use chrono::Utc;

    fn sample_entry() -> LibraryEntry {
        LibraryEntry {
            id: "tt12637874".to_string(),
            media_type: "series".to_string(),
            title: "Fallout".to_string(),
            poster: None,
            background: None,
            year: Some("2024".to_string()),
            imdb_rating: Some("8.4".to_string()),
            genres: Vec::new(),
            runtime_min: None,
            status: None,
            favorite: false,
            rating: None,
            collections: Vec::new(),
            last_episode: None,
            last_season: None,
            last_episode_num: None,
            resume_position_sec: 0.0,
            duration_sec: 0.0,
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
    fn continue_watching_formats_series_movie_near_end_and_unknown_duration() {
        let mut ep = sample_entry();
        ep.last_episode = Some("S1 E4".to_string());
        ep.duration_sec = 3600.0;
        ep.resume_position_sec = 2520.0; // 18 min left
        assert_eq!(format_continue_watching_subtitle(&ep), "S1 E4 · 18 dk kaldı");

        let mut mov = sample_entry();
        mov.media_type = "movie".to_string();
        mov.duration_sec = 7200.0;
        mov.resume_position_sec = 4680.0; // 42 min left
        assert_eq!(format_continue_watching_subtitle(&mov), "42 dk kaldı");

        let mut near_end = sample_entry();
        near_end.last_season = Some(2);
        near_end.last_episode_num = Some(8);
        near_end.duration_sec = 3000.0;
        near_end.resume_position_sec = 2965.0; // 35 sec left
        assert_eq!(
            format_continue_watching_subtitle(&near_end),
            "S2 E8 · <1 dk kaldı"
        );

        let mut long_movie = sample_entry();
        long_movie.media_type = "movie".to_string();
        long_movie.duration_sec = 9000.0;
        long_movie.resume_position_sec = 1800.0; // 120 min left
        assert_eq!(format_continue_watching_subtitle(&long_movie), "2 sa kaldı");

        let mut unknown = sample_entry();
        unknown.last_episode = Some("S1 E1".to_string());
        unknown.duration_sec = 0.0;
        unknown.resume_position_sec = 0.0;
        assert_eq!(format_continue_watching_subtitle(&unknown), "S1 E1 · %6");
    }

    #[test]
    fn undo_dismiss_pill_formats_and_truncates_cleanly() {
        assert_eq!(
            format_undo_dismiss_pill_label("Dune: Part Two"),
            "Gizlendi: Dune: Part Two · Geri Al"
        );
        let long_out = format_undo_dismiss_pill_label(
            "A Very Long Cinema Title With Lots Of Words For Testing Truncation",
        );
        assert!(long_out.starts_with("Gizlendi: "));
        assert!(long_out.ends_with(" · Geri Al"));
        assert!(long_out.contains("..."));
    }

    #[test]
    fn width_hint_strips_existing_fragment_and_appends_512() {
        assert_eq!(
            with_width_hint("https://images.metahub.space/background/medium/tt15239678/img", 512),
            "https://images.metahub.space/background/medium/tt15239678/img#w=512"
        );
        assert_eq!(
            with_width_hint(
                "https://images.metahub.space/background/medium/tt15239678/img#w=1280",
                512
            ),
            "https://images.metahub.space/background/medium/tt15239678/img#w=512"
        );
        assert_eq!(with_width_hint("   ", 512), "");
    }

    #[test]
    fn undo_remove_continue_pill_formats_and_decodes_entities() {
        assert_eq!(
            format_undo_remove_continue_pill_label("Law &amp; Order"),
            "Kaldırıldı: Law & Order · Geri Al"
        );
    }

    #[test]
    fn home_vertical_window_cuts_frame1_rails_and_preserves_total_height() {
        let heights = vec![250.0, 360.0, 360.0, 360.0, 360.0, 360.0, 360.0, 360.0, 360.0, 360.0];
        let gap = 34.0;
        let total_h: f32 = heights.iter().sum::<f32>() + (heights.len() - 1) as f32 * gap;

        // Frame 1 at 1280x827 (scroll_y = 0, hero_h = 446): only ~2-3 rails mounted instead of 10!
        let f1 = compute_home_vertical_window(0.0, 827.0, 446.0, 10.0, gap, &heights, 1)
            .expect("window");
        assert_eq!(f1.first_idx, 0);
        assert!(f1.last_idx <= 3, "Frame 1 should mount at most 4 rails, got 0..={}", f1.last_idx);
        let f1_mounted_h: f32 = heights[f1.first_idx..=f1.last_idx].iter().sum::<f32>()
            + (f1.last_idx - f1.first_idx) as f32 * gap;
        assert!(((f1.top_spacer_px + f1_mounted_h + f1.bottom_spacer_px) - total_h).abs() < 0.1);

        // Mid-scroll preserves exact total height
        let mid = compute_home_vertical_window(2100.0, 827.0, 446.0, 10.0, gap, &heights, 1)
            .expect("mid window");
        assert!(mid.first_idx > 0);
        assert!(mid.last_idx < heights.len());
        let mid_mounted_h: f32 = heights[mid.first_idx..=mid.last_idx].iter().sum::<f32>()
            + (mid.last_idx - mid.first_idx) as f32 * gap;
        assert!(((mid.top_spacer_px + mid_mounted_h + mid.bottom_spacer_px) - total_h).abs() < 0.1);
    }
}
