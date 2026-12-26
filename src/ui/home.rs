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
    icon_arrow_right, icon_check, icon_chevron, icon_film_reel, icon_fullscreen_mini,
    icon_play_solid, icon_plus, icon_speaker_mini, localize_genre_tr,
    render_cinema_poster_card_sized, render_horizontal_scroll_rail,
    render_recommendation_poster_card_sized, sanitize_synopsis_source, truncate_words,
};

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
/// 2. ZERO 12-pill genre strip — flows straight from hero scrim into mouse-draggable 120fps horizontal rails
/// 3. Luxury artwork-first cinema poster cards opening the full Movie/Series Detail page on click!
pub fn render_home(app: &AetherApp, t: &ThemeTokens, cx: &mut Context<AetherApp>) -> AnyElement {
    let continue_items = app.home_continue_watching();
    let stremio_lib_items = app.home_stremio_shelf();
    let top_rated_mixed = app.home_top_rated_mixed();
    let new_releases_mixed = app.home_new_releases_mixed();
    let has_continue = !continue_items.is_empty();
    let show_taste_rail = app.taste_profile.is_some()
        && (!app.taste_recs.is_empty()
            || app.taste_recs_loading
            || app.last_dismissed_title.is_some());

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
                // 2. Lush Curated Editorial Rails (zero pill strip above!)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(t.s(34.0))
                        .px(t.s(28.0))
                        .pt(t.s(10.0))
                        // Rail 1: İzlemeye Devam Et (clean 16:9 widescreen cards)
                        .when(has_continue, |el| {
                            el.child(render_continue_row(app, continue_items, t, cx))
                        })
                        // Personalized Taste Rail right after Continue Watching when active
                        .when(has_continue && show_taste_rail, |el| {
                            if let Some(profile) = app.taste_profile.as_ref() {
                                el.child(render_taste_row(app, profile, t, cx))
                            } else {
                                el
                            }
                        })
                        // Rail 2: Top 10 Trend Filmler
                        .child(render_top10_numbered_row(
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
                        ))
                        // Rail 3: Top 10 Popüler Diziler
                        .child(render_top10_numbered_row(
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
                        ))
                        // Personalized Taste Rail right after Top 10 Series when Continue Watching is empty
                        .when(!has_continue && show_taste_rail, |el| {
                            if let Some(profile) = app.taste_profile.as_ref() {
                                el.child(render_taste_row(app, profile, t, cx))
                            } else {
                                el
                            }
                        })
                        // Rail 4: Stremio Kütüphanem
                        .when(!stremio_lib_items.is_empty(), |el| {
                            el.child(render_stremio_library_row(app, stremio_lib_items, t, cx))
                        })
                        // Rail 5: IMDb Başyapıtlar
                        .when(!top_rated_mixed.is_empty() || app.home_loading, |el| {
                            el.child(render_poster_row(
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
                            ))
                        })
                        // Rail 6: Yeni Çıkanlar
                        .when(!new_releases_mixed.is_empty() || app.home_loading, |el| {
                            el.child(render_poster_row(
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
                            ))
                        })
                        // Rail 7: Bilim Kurgu & Gerilim
                        .when(!app.home_bundle.scifi_thriller.is_empty(), |el| {
                            el.child(render_poster_row(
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
                            ))
                        })
                        // Rail 8: Aksiyon & Macera
                        .when(!app.home_bundle.action_adventure.is_empty(), |el| {
                            el.child(render_poster_row(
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
                            ))
                        })
                        // Rail 9: Suç & Dram
                        .when(!app.home_bundle.crime_drama.is_empty(), |el| {
                            el.child(render_poster_row(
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
                            ))
                        })
                        // Rail 10: Animasyon & Fantastik
                        .when(!app.home_bundle.animation_picks.is_empty(), |el| {
                            el.child(render_poster_row(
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
                            ))
                        }),
                )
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
            let cards: Vec<AnyElement> = app
                .taste_recs
                .iter()
                .take(24)
                .enumerate()
                .map(|(idx, item)| {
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
                })
                .collect();

            render_horizontal_scroll_rail(
                TASTE_RAIL_ID,
                count,
                visible_cols,
                t.s(16.0),
                arrow_top,
                cards,
                app,
                t,
                cx,
            )
        })
        .into_any_element()
}

/// Formats remaining playback duration cleanly for "İzlemeye Devam Et" cards:
/// - Series with known duration: `"S1 E4 · 18 dk kaldı"` (or `"S1 E4 · <1 dk kaldı"` near end)
/// - Movie with known duration: `"42 dk kaldı"` (or `"1 sa 15 dk kaldı"`, `"<1 dk kaldı"`)
/// - Fallback when duration is unknown: percentage (`"S1 E4 · %42"`, `"2024 · %42"`, or `"%42"`).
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

/// Rail 1: Clean 16:9 widescreen "İzlemeye Devam Et" cards with smooth mouse-scrollable rail.
fn render_continue_row(
    app: &AetherApp,
    entries: &[LibraryEntry],
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let card_w = t.s(280.0);
    let img_h = t.s(158.0);

    let cards: Vec<AnyElement> = entries
        .iter()
        .map(|entry| {
            let id = entry.id.clone();
            let media_type = entry.media_type.clone();
            let art_url = entry
                .background
                .clone()
                .or_else(|| metahub_background_url(&entry.id))
                .or_else(|| entry.poster.clone());
            let progress = entry.progress_ratio().max(0.06);
            let sub_label = format_continue_watching_subtitle(entry);
            let fallback_bg = t.bg_elevated;
            let title_copy = entry.title.clone();
            let resume_item = MetaSummary {
                id: entry.id.clone(),
                media_type: entry.media_type.clone(),
                name: entry.title.clone(),
                poster: entry.poster.clone(),
                background: entry.background.clone(),
                logo: None,
                description: None,
                release_info: entry.year.clone(),
                imdb_rating: entry.imdb_rating.clone(),
                genres: entry.genres.clone(),
                runtime: entry.runtime_min.map(|m| format!("{m} min")),
            };
            let play_btn_id = SharedString::from(format!("cw-play-{}", entry.id));

            div()
                .id(SharedString::from(format!("cw-card-{}", entry.id)))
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
                        .hover(|s| s.border_color(rgba(0xffffff3d)))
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
                                .hover(|s| s.bg(rgba(0x1b1e2af2)).border_color(rgba(0xffffff88)))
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
        })
        .collect();

    div()
        .flex()
        .flex_col()
        .gap(t.s(12.0))
        .child(render_rail_header(
            "row-continue",
            "İzlemeye Devam Et",
            RailSeeAllTarget::Library(LibraryFilterTab::ContinueWatching),
            t,
            cx,
        ))
        .child(render_horizontal_scroll_rail(
            "row-continue-watching",
            entries.len(),
            3,
            t.s(16.0),
            t.s(61.0),
            cards,
            app,
            t,
            cx,
        ))
        .into_any_element()
}

/// Synced Stremio Library horizontal rail using luxury artwork-first responsive poster cards.
fn render_stremio_library_row(
    app: &AetherApp,
    entries: &[LibraryEntry],
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let (card_w, poster_h) = compute_responsive_poster_card_size(app.viewport_width_px, t);
    let visible_cols = compute_responsive_grid_columns(app.viewport_width_px, t);
    let arrow_top = px(((poster_h.as_f32() - t.s(36.0).as_f32()) * 0.5).max(80.0));

    let cards: Vec<AnyElement> = entries
        .iter()
        .enumerate()
        .map(|(idx, e)| {
            let ratio = e.progress_ratio();
            let item = MetaSummary {
                id: e.id.clone(),
                media_type: e.media_type.clone(),
                name: e.title.clone(),
                poster: e.poster.clone(),
                background: e.background.clone(),
                logo: None,
                description: None,
                release_info: e.year.clone(),
                imdb_rating: e.imdb_rating.clone(),
                genres: e.genres.clone(),
                runtime: e.runtime_min.map(|m| format!("{m} min")),
            };
            render_cinema_poster_card_sized(
                &format!("stremio-lib-row-{idx}-{}", item.id),
                &item,
                (ratio > 0.02 && ratio < 0.96).then_some(ratio),
                None,
                card_w,
                poster_h,
                t,
                cx,
            )
        })
        .collect();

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
        .child(render_horizontal_scroll_rail(
            "row-stremio-lib",
            entries.len(),
            visible_cols,
            t.s(16.0),
            arrow_top,
            cards,
            app,
            t,
            cx,
        ))
        .into_any_element()
}

/// Netflix-style bold editorial numbered Top 10 rail (`1`..`10`) with 120fps `<` / `>` arrows,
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
    let visible_cols = compute_responsive_grid_columns(app.viewport_width_px, t).saturating_sub(1).max(3);
    let arrow_top = px(((poster_h.as_f32() - t.s(36.0).as_f32()) * 0.5).max(80.0));

    div()
        .flex()
        .flex_col()
        .gap(t.s(12.0))
        .child(render_rail_header(row_id, title, see_all, t, cx))
        .child(if loading && items.is_empty() {
            render_skeleton_row_responsive(app.viewport_width_px, t)
        } else {
            let count = items.len().min(10);
            let cards: Vec<AnyElement> = items
                .iter()
                .take(10)
                .enumerate()
                .map(|(idx, item)| {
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
                })
                .collect();

            render_horizontal_scroll_rail(
                row_id,
                count,
                visible_cols,
                t.s(16.0),
                arrow_top,
                cards,
                app,
                t,
                cx,
            )
        })
        .into_any_element()
}

/// Clean horizontal mouse-scrollable 2:3 cinema poster rail with 120fps `<` / `>` arrows & drag.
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
            let cards: Vec<AnyElement> = items
                .iter()
                .take(24)
                .enumerate()
                .map(|(idx, item)| {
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
                })
                .collect();

            render_horizontal_scroll_rail(
                row_id,
                count,
                visible_cols,
                t.s(16.0),
                arrow_top,
                cards,
                app,
                t,
                cx,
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
    use super::{format_continue_watching_subtitle, format_undo_dismiss_pill_label};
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
}
