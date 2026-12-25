use gpui::{div, prelude::*, px, rgba, AnyElement, Context, FontWeight, ScrollEvent, SharedString};

use crate::api::discover::DiscoverTheme;
use crate::api::stremio::{DiscoverSort, DiscoverYearRange};
use crate::app::{ActiveInput, AetherApp, DiscoverCatalogSource, OpenDropdown};
use crate::ui::home::render_skeleton_row_responsive;
use crate::ui::theme::ThemeTokens;
use crate::ui::{
    compute_responsive_poster_card_size, format_tr_number, icon_close, icon_search_glass,
    icon_shuffle, render_active_filter_chip, render_cinema_poster_card_sized,
    render_dropdown_trigger, render_popover_item, render_popover_menu, render_text_tab,
    truncate_words,
};

/// 17 curated Turkish genres mapped cleanly to verified Cinemeta v3 & IMDb genre names.
pub const DISCOVER_TURKISH_GENRES: &[(&str, &str)] = &[
    ("Tümü", ""),
    ("Aksiyon", "Action"),
    ("Bilim Kurgu", "Sci-Fi"),
    ("Gerilim", "Thriller"),
    ("Suç", "Crime"),
    ("Dram", "Drama"),
    ("Komedi", "Comedy"),
    ("Macera", "Adventure"),
    ("Fantastik", "Fantasy"),
    ("Animasyon", "Animation"),
    ("Korku", "Horror"),
    ("Gizem", "Mystery"),
    ("Romantik", "Romance"),
    ("Belgesel", "Documentary"),
    ("Savaş", "War"),
    ("Tarih", "History"),
    ("Aile", "Family"),
];

fn active_genre_label_tr(api_genre: &str) -> &'static str {
    DISCOVER_TURKISH_GENRES
        .iter()
        .find(|(_, api)| *api == api_genre)
        .map(|(lbl, _)| *lbl)
        .unwrap_or("Tümü")
}

fn discover_sort_label_tr(sort: DiscoverSort) -> &'static str {
    match sort {
        DiscoverSort::Recommended => "Popüler",
        DiscoverSort::ImdbDesc => "IMDb ↓",
        DiscoverSort::NewestDesc => "En Yeni",
        DiscoverSort::TitleAsc => "A–Z",
    }
}

fn short_catalog_label(source: &DiscoverCatalogSource) -> String {
    match source {
        DiscoverCatalogSource::ImdbAdvanced => "IMDb Gelişmiş".to_string(),
        DiscoverCatalogSource::Cinemeta(id) => match id.as_str() {
            "imdbRating" => "IMDb En İyiler".to_string(),
            "year" => "Yeni Çıkanlar".to_string(),
            _ => "Popüler".to_string(),
        },
        DiscoverCatalogSource::Addon {
            addon_name,
            catalog_name,
            ..
        } => truncate_words(&format!("{addon_name} · {catalog_name}"), 22),
    }
}

/// Anti-AI-Slop server-side `Keşfet` experience (Apple TV+ x Linear x Zed x Stremio):
/// - ONE single sticky 48px hairline toolbar:
///   - Left: `Keşfet` + borderless tabs (`Filmler | Diziler | Tümü`) + live server total (`50 / 1.240`)
///   - Right: 5 quiet 34px dropdowns (`Tema`, `Tür`, `Katalog`, `Filtreler`, `Sırala`) + ghost `Rastgele`
/// - ZERO exposed pill walls, ZERO nested boxes-in-boxes
/// - Conditional removable active-filter chip strip ONLY when non-default (0px height at rest!)
/// - O(1) memoized `app.filtered_discover_items()` + pixel-flush responsive poster grid!
pub fn render_discover(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let filtered_items = app.filtered_discover_items();
    let (card_w, poster_h) = compute_responsive_poster_card_size(app.viewport_width_px, t);

    let extra_filter_count = usize::from(app.discover_filter.year_range != DiscoverYearRange::All)
        + usize::from(app.discover_filter.min_imdb.is_some())
        + usize::from(app.discover_filter.hide_completed);

    let custom_topic_trimmed = app.discover_custom_topic.trim();
    let theme_non_default = app.discover_theme.is_some() || !custom_topic_trimmed.is_empty();
    let theme_label = if let Some(theme) = app.discover_theme {
        theme.label_tr().to_string()
    } else if !custom_topic_trimmed.is_empty() {
        truncate_words(custom_topic_trimmed, 18)
    } else {
        "Tümü".to_string()
    };

    let catalog_non_default = !matches!(
        app.discover_catalog_source,
        DiscoverCatalogSource::ImdbAdvanced
    ) && !matches!(
        app.discover_catalog_source,
        DiscoverCatalogSource::Cinemeta(ref cid) if cid == "top"
    );
    let genre_non_default = !app.discover_genre.is_empty();
    let sort_non_default = app.discover_filter.sort != DiscoverSort::Recommended;

    let has_active_chips = theme_non_default
        || genre_non_default
        || catalog_non_default
        || extra_filter_count > 0
        || sort_non_default;

    let theme_open = app.open_dropdown == OpenDropdown::DiscoverTheme;
    let genre_open = app.open_dropdown == OpenDropdown::DiscoverGenre;
    let catalog_open = app.open_dropdown == OpenDropdown::DiscoverCatalog;
    let filters_open = app.open_dropdown == OpenDropdown::DiscoverFilters;
    let sort_open = app.open_dropdown == OpenDropdown::DiscoverSort;

    let is_movies = app.discover_type == "movie";
    let is_series = app.discover_type == "series";
    let is_all = !is_movies && !is_series;

    let count_text = match app.discover_total {
        Some(total) if total > filtered_items.len() as u64 => format!(
            "{} / {}",
            format_tr_number(filtered_items.len() as u64),
            format_tr_number(total)
        ),
        _ => format_tr_number(filtered_items.len() as u64),
    };

    let hover_control = t.bg_control_hover;
    let hover_surface = t.bg_surface_hover;
    let text_primary = t.text_primary;

    div()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        // 1. Sticky 48px Minimalist Single-Line Toolbar (OUTSIDE smooth-scroll so popovers NEVER clip!)
        .child(
            div()
                .flex_shrink_0()
                .w_full()
                .h(t.s(48.0))
                .px(t.s(28.0))
                .border_b_1()
                .border_color(t.border_subtle)
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(t.s(14.0))
                // Left: Quiet title + Borderless Text Tabs (Filmler | Diziler | Tümü) + live count
                .child(
                    div()
                        .h_full()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(18.0))
                        .child(
                            div()
                                .text_size(t.s(19.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_primary)
                                .child("Keşfet"),
                        )
                        .child(
                            div()
                                .h_full()
                                .flex()
                                .flex_row()
                                .items_end()
                                .gap(t.s(14.0))
                                .child(render_text_tab(
                                    "disc-tab-movie",
                                    "Filmler",
                                    None,
                                    is_movies,
                                    t,
                                    |this, _, _, cx| {
                                        this.close_dropdown(cx);
                                        this.select_discover_type("movie".to_string(), cx);
                                    },
                                    cx,
                                ))
                                .child(render_text_tab(
                                    "disc-tab-series",
                                    "Diziler",
                                    None,
                                    is_series,
                                    t,
                                    |this, _, _, cx| {
                                        this.close_dropdown(cx);
                                        this.select_discover_type("series".to_string(), cx);
                                    },
                                    cx,
                                ))
                                .child(render_text_tab(
                                    "disc-tab-all",
                                    "Tümü",
                                    None,
                                    is_all,
                                    t,
                                    |this, _, _, cx| {
                                        this.close_dropdown(cx);
                                        this.select_discover_type("all".to_string(), cx);
                                    },
                                    cx,
                                )),
                        )
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .text_color(t.text_muted)
                                .child(count_text),
                        ),
                )
                // Right: 5 Quiet 34px Dropdown Triggers + Ghost Rastgele Trigger
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(7.0))
                        // Dropdown 1: Tema (2-Column Apple/Zed Popover with Inline Custom Topic Search + 16 Themes)
                        .child(
                            div()
                                .relative()
                                .child(render_dropdown_trigger(
                                    "disc-dd-theme",
                                    Some("Tema:"),
                                    theme_label,
                                    None,
                                    theme_open,
                                    theme_non_default,
                                    t,
                                    |this, _, _, cx| {
                                        this.toggle_dropdown(OpenDropdown::DiscoverTheme, cx);
                                    },
                                    cx,
                                ))
                                .when(theme_open, |el| {
                                    el.child(render_discover_theme_popover(app, t, cx))
                                }),
                        )
                        // Dropdown 2: Tür (2-Column 17-Genre Popover)
                        .child(
                            div()
                                .relative()
                                .child(render_dropdown_trigger(
                                    "disc-dd-genre",
                                    Some("Tür:"),
                                    active_genre_label_tr(&app.discover_genre),
                                    None,
                                    genre_open,
                                    genre_non_default,
                                    t,
                                    |this, _, _, cx| {
                                        this.toggle_dropdown(OpenDropdown::DiscoverGenre, cx);
                                    },
                                    cx,
                                ))
                                .when(genre_open, |el| {
                                    let grid = div()
                                        .w_full()
                                        .flex()
                                        .flex_row()
                                        .flex_wrap()
                                        .gap(px(4.0))
                                        .children(DISCOVER_TURKISH_GENRES.iter().map(
                                            |(label, api_genre)| {
                                                let selected = app.discover_genre == *api_genre;
                                                let api_owned = (*api_genre).to_string();
                                                div().w(t.s(154.0)).child(render_popover_item(
                                                    format!("pop-genre-{label}"),
                                                    *label,
                                                    selected,
                                                    t,
                                                    move |this, _, _, cx| {
                                                        this.select_discover_genre(
                                                            api_owned.clone(),
                                                            cx,
                                                        );
                                                        this.close_dropdown(cx);
                                                    },
                                                    cx,
                                                ))
                                            },
                                        ))
                                        .into_any_element();
                                    el.child(render_popover_menu(
                                        "pop-disc-genre-menu",
                                        t.s(332.0),
                                        false,
                                        t,
                                        grid,
                                        cx,
                                    ))
                                }),
                        )
                        // Dropdown 3: Katalog (IMDb Gelişmiş + Cinemeta + Synced User Stremio Addons)
                        .child(
                            div()
                                .relative()
                                .child(render_dropdown_trigger(
                                    "disc-dd-catalog",
                                    Some("Katalog:"),
                                    short_catalog_label(&app.discover_catalog_source),
                                    None,
                                    catalog_open,
                                    catalog_non_default,
                                    t,
                                    |this, _, _, cx| {
                                        this.toggle_dropdown(OpenDropdown::DiscoverCatalog, cx);
                                    },
                                    cx,
                                ))
                                .when(catalog_open, |el| {
                                    // Compute addon catalogs lazily ONLY while popover is open (0 allocs on scroll!)
                                    let mt_query = if app.discover_type == "all" {
                                        None
                                    } else {
                                        Some(app.discover_type.as_str())
                                    };
                                    let addon_catalogs: Vec<_> = app
                                        .session
                                        .discoverable_catalogs(mt_query)
                                        .into_iter()
                                        .filter(|c| !c.is_cinemeta)
                                        .take(8)
                                        .collect();
                                    let has_addons = !addon_catalogs.is_empty();
                                    let imdb_selected = matches!(
                                        app.discover_catalog_source,
                                        DiscoverCatalogSource::ImdbAdvanced
                                    );
                                    let menu_body = div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(render_popover_item(
                                            "pop-cat-imdb-advanced",
                                            "IMDb Gelişmiş",
                                            imdb_selected,
                                            t,
                                            |this, _, _, cx| {
                                                this.select_discover_catalog(
                                                    DiscoverCatalogSource::ImdbAdvanced,
                                                    cx,
                                                );
                                                this.close_dropdown(cx);
                                            },
                                            cx,
                                        ))
                                        .children(
                                            [
                                                ("Cinemeta Popüler", "top"),
                                                ("IMDb En İyiler", "imdbRating"),
                                                ("Yeni Çıkanlar", "year"),
                                            ]
                                            .into_iter()
                                            .map(|(label, cid)| {
                                                let selected = matches!(
                                                    app.discover_catalog_source,
                                                    DiscoverCatalogSource::Cinemeta(ref c)
                                                        if c == cid
                                                );
                                                let cid_owned = cid.to_string();
                                                render_popover_item(
                                                    format!("pop-cat-{cid}"),
                                                    label,
                                                    selected,
                                                    t,
                                                    move |this, _, _, cx| {
                                                        this.select_discover_catalog(
                                                            DiscoverCatalogSource::Cinemeta(
                                                                cid_owned.clone(),
                                                            ),
                                                            cx,
                                                        );
                                                        this.close_dropdown(cx);
                                                    },
                                                    cx,
                                                )
                                            }),
                                        )
                                        .when(has_addons, |mel| {
                                            mel.child(
                                                div()
                                                    .mt(px(6.0))
                                                    .pt(px(6.0))
                                                    .border_t_1()
                                                    .border_color(t.border_hairline)
                                                    .px(t.s(10.0))
                                                    .pb(px(4.0))
                                                    .text_size(t.s(10.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.text_muted)
                                                    .child("EKLENTİ KATALOGLARI"),
                                            )
                                            .children(addon_catalogs.iter().enumerate().map(
                                                |(idx, dc)| {
                                                    let selected = matches!(
                                                        &app.discover_catalog_source,
                                                        DiscoverCatalogSource::Addon {
                                                            addon_base_url,
                                                            catalog_id,
                                                            ..
                                                        } if addon_base_url == &dc.addon_base_url
                                                            && catalog_id == &dc.catalog.id
                                                    );
                                                    let label = truncate_words(
                                                        &format!(
                                                            "{} · {}",
                                                            dc.addon_name,
                                                            dc.catalog.display_name()
                                                        ),
                                                        28,
                                                    );
                                                    let src = DiscoverCatalogSource::Addon {
                                                        addon_base_url: dc.addon_base_url.clone(),
                                                        addon_name: dc.addon_name.clone(),
                                                        catalog_id: dc.catalog.id.clone(),
                                                        catalog_name: dc
                                                            .catalog
                                                            .display_name()
                                                            .to_string(),
                                                        catalog_type: dc
                                                            .catalog
                                                            .catalog_type
                                                            .clone(),
                                                    };
                                                    render_popover_item(
                                                        format!("pop-addon-cat-{idx}"),
                                                        label,
                                                        selected,
                                                        t,
                                                        move |this, _, _, cx| {
                                                            this.select_discover_catalog(
                                                                src.clone(),
                                                                cx,
                                                            );
                                                            this.close_dropdown(cx);
                                                        },
                                                        cx,
                                                    )
                                                },
                                            ))
                                        })
                                        .into_any_element();
                                    el.child(render_popover_menu(
                                        "pop-disc-catalog-menu",
                                        t.s(248.0),
                                        true,
                                        t,
                                        menu_body,
                                        cx,
                                    ))
                                }),
                        )
                        // Dropdown 4: Filtreler (Server-side Dönem + Min IMDb + İzlediklerimi Gizle)
                        .child(
                            div()
                                .relative()
                                .child(render_dropdown_trigger(
                                    "disc-dd-filters",
                                    None,
                                    "Filtreler",
                                    Some(extra_filter_count),
                                    filters_open,
                                    extra_filter_count > 0,
                                    t,
                                    |this, _, _, cx| {
                                        this.toggle_dropdown(OpenDropdown::DiscoverFilters, cx);
                                    },
                                    cx,
                                ))
                                .when(filters_open, |el| {
                                    el.child(render_discover_filters_popover(
                                        app,
                                        extra_filter_count,
                                        t,
                                        cx,
                                    ))
                                }),
                        )
                        // Dropdown 5: Sırala
                        .child(
                            div()
                                .relative()
                                .child(render_dropdown_trigger(
                                    "disc-dd-sort",
                                    Some("Sırala:"),
                                    discover_sort_label_tr(app.discover_filter.sort),
                                    None,
                                    sort_open,
                                    sort_non_default,
                                    t,
                                    |this, _, _, cx| {
                                        this.toggle_dropdown(OpenDropdown::DiscoverSort, cx);
                                    },
                                    cx,
                                ))
                                .when(sort_open, |el| {
                                    let body = div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .children(DiscoverSort::ALL.iter().map(|&srt| {
                                            let selected = app.discover_filter.sort == srt;
                                            render_popover_item(
                                                format!("pop-sort-{:?}", srt),
                                                discover_sort_label_tr(srt),
                                                selected,
                                                t,
                                                move |this, _, _, cx| {
                                                    this.select_discover_sort(srt, cx);
                                                    this.close_dropdown(cx);
                                                },
                                                cx,
                                            )
                                        }))
                                        .into_any_element();
                                    el.child(render_popover_menu(
                                        "pop-disc-sort-menu",
                                        t.s(196.0),
                                        true,
                                        t,
                                        body,
                                        cx,
                                    ))
                                }),
                        )
                        // Quiet Ghost Rastgele Trigger -> opens Quick-Preview Cinema Sheet directly!
                        .child(
                            div()
                                .id("disc-random-preview-btn")
                                .h(t.s(34.0))
                                .px(t.s(10.0))
                                .rounded(px(8.0))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .text_size(t.s(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_secondary)
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_control).text_color(text_primary))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.close_dropdown(cx);
                                    this.open_random_preview(cx);
                                }))
                                .child(icon_shuffle(t.s(13.0), t.text_secondary))
                                .child("Rastgele"),
                        ),
                ),
        )
        // 2. Conditional Active Filter Chips Strip — ONLY visible when >= 1 filter is non-default (0px at rest!)
        .when(has_active_chips, |el| {
            let mut chips: Vec<AnyElement> = Vec::new();
            if let Some(theme) = app.discover_theme {
                chips.push(render_active_filter_chip(
                    "disc-chip-theme",
                    format!("Tema: {}", theme.label_tr()),
                    t,
                    |this, _, _, cx| {
                        this.clear_discover_topic(cx);
                    },
                    cx,
                ));
            } else if !custom_topic_trimmed.is_empty() {
                chips.push(render_active_filter_chip(
                    "disc-chip-topic",
                    format!("Konu: {}", truncate_words(custom_topic_trimmed, 24)),
                    t,
                    |this, _, _, cx| {
                        this.clear_discover_topic(cx);
                    },
                    cx,
                ));
            }
            if genre_non_default {
                let lbl = active_genre_label_tr(&app.discover_genre);
                chips.push(render_active_filter_chip(
                    "disc-chip-genre",
                    format!("Tür: {lbl}"),
                    t,
                    |this, _, _, cx| {
                        this.select_discover_genre(String::new(), cx);
                    },
                    cx,
                ));
            }
            if catalog_non_default {
                let lbl = short_catalog_label(&app.discover_catalog_source);
                chips.push(render_active_filter_chip(
                    "disc-chip-catalog",
                    lbl,
                    t,
                    |this, _, _, cx| {
                        this.select_discover_catalog(DiscoverCatalogSource::default(), cx);
                    },
                    cx,
                ));
            }
            if app.discover_filter.year_range != DiscoverYearRange::All {
                chips.push(render_active_filter_chip(
                    "disc-chip-year",
                    app.discover_filter.year_range.label_tr(),
                    t,
                    |this, _, _, cx| {
                        this.select_discover_year_range(DiscoverYearRange::All, cx);
                    },
                    cx,
                ));
            }
            if let Some(min_r) = app.discover_filter.min_imdb {
                chips.push(render_active_filter_chip(
                    "disc-chip-imdb",
                    format!("IMDb {min_r:.1}+"),
                    t,
                    |this, _, _, cx| {
                        this.select_discover_min_imdb(None, cx);
                    },
                    cx,
                ));
            }
            if app.discover_filter.hide_completed {
                chips.push(render_active_filter_chip(
                    "disc-chip-hide-watched",
                    "İzlenenler Gizli",
                    t,
                    |this, _, _, cx| {
                        this.toggle_discover_hide_completed(cx);
                    },
                    cx,
                ));
            }
            if sort_non_default {
                chips.push(render_active_filter_chip(
                    "disc-chip-sort",
                    format!("Sırala: {}", discover_sort_label_tr(app.discover_filter.sort)),
                    t,
                    |this, _, _, cx| {
                        this.select_discover_sort(DiscoverSort::Recommended, cx);
                    },
                    cx,
                ));
            }

            el.child(
                div()
                    .flex_shrink_0()
                    .w_full()
                    .px(t.s(28.0))
                    .py(t.s(8.0))
                    .border_b_1()
                    .border_color(t.border_hairline)
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(t.s(6.0))
                    .children(chips)
                    .child(
                        div()
                            .id("disc-chips-clear-all")
                            .px(t.s(8.0))
                            .py(px(3.0))
                            .text_size(t.s(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_muted)
                            .cursor_pointer()
                            .hover(move |s| s.text_color(text_primary))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.reset_discover_filters(cx);
                            }))
                            .child("Temizle"),
                    ),
            )
        })
        // 3. Spacious Responsive Full-Viewport Cinema Poster Wall (>= 88% viewport artwork!)
        .child(
            div()
                .id("discover-scroll-root")
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .overflow_hidden()
                .track_scroll(app.discover_scroll.handle())
                .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                    if this.discover_scroll.on_vertical_wheel(ev) {
                        this.dismiss_hover_stage_if_unpinned(cx);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .w_full()
                        .flex_shrink_0()
                        .px(t.s(28.0))
                        .pt(t.s(20.0))
                        .pb(t.s(56.0))
                        .child(if app.discover_loading && filtered_items.is_empty() {
                            render_skeleton_row_responsive(app.viewport_width_px, t)
                        } else if filtered_items.is_empty() {
                            div()
                                .py(t.s(64.0))
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(t.s(10.0))
                                .child(
                                    div()
                                        .text_size(t.s(15.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_primary)
                                        .child("Bu filtre kombinasyonuyla eşleşen yapım bulunamadı"),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(12.5))
                                        .text_color(t.text_muted)
                                        .child("Tema, dönem veya IMDb sınırını esneterek daha fazla içerik görebilirsiniz."),
                                )
                                .child(
                                    div()
                                        .id("disc-empty-reset")
                                        .mt(t.s(6.0))
                                        .h(t.s(36.0))
                                        .px(t.s(18.0))
                                        .rounded(t.pill_radius())
                                        .bg(t.cta_bg)
                                        .text_color(t.cta_text)
                                        .flex()
                                        .items_center()
                                        .text_size(t.s(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.reset_discover_filters(cx);
                                        }))
                                        .child("Filtreleri Temizle"),
                                )
                                .into_any_element()
                        } else {
                            div()
                                .flex()
                                .flex_col()
                                .gap(t.s(28.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .flex_wrap()
                                        .gap_x(t.s(16.0))
                                        .gap_y(t.s(24.0))
                                        .children(filtered_items.iter().enumerate().map(
                                            |(idx, item)| {
                                                let progress = app
                                                    .library
                                                    .get(&item.id)
                                                    .map(|e| e.progress_ratio())
                                                    .filter(|&r| r > 0.02 && r < 0.96);
                                                render_cinema_poster_card_sized(
                                                    &format!("disc-card-{idx}-{}", item.id),
                                                    item,
                                                    progress,
                                                    None,
                                                    card_w,
                                                    poster_h,
                                                    t,
                                                    cx,
                                                )
                                            },
                                        )),
                                )
                                .when(app.discover_has_more, |el| {
                                    el.child(
                                        div().flex().justify_center().pt(t.s(4.0)).child(
                                            div()
                                                .id("disc-load-more-btn")
                                                .h(t.s(38.0))
                                                .px(t.s(22.0))
                                                .rounded(px(8.0))
                                                .bg(t.bg_control)
                                                .border_1()
                                                .border_color(t.border_subtle)
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_size(t.s(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(t.text_primary)
                                                .cursor_pointer()
                                                .hover(move |s| s.bg(hover_surface))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.load_more_discover(cx);
                                                }))
                                                .child(if app.discover_loading_more {
                                                    "Yükleniyor..."
                                                } else {
                                                    "Daha Fazla Yükle"
                                                }),
                                        ),
                                    )
                                })
                                .into_any_element()
                        }),
                ),
        )
        .into_any_element()
}

/// Crisp 2-column Apple/Zed `Tema` floating popover (`430px`) with:
/// - Top compact inline custom topic search input (`ActiveInput::DiscoverTopic`, Enter or button to search)
/// - `Tümü` reset row + all 16 curated Turkish themes (`Post-Apokaliptik`, `Distopya`, `Hayatta Kalma`, etc.)
fn render_discover_theme_popover(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let topic_focused = app.active_input == ActiveInput::DiscoverTopic;
    let topic_has_text = !app.discover_custom_topic.trim().is_empty();
    let all_selected = app.discover_theme.is_none() && !topic_has_text;
    let cta_hover = t.cta_bg_hover;
    let hover_bg = t.bg_surface_hover;

    let input_display = if app.discover_custom_topic.is_empty() {
        if topic_focused {
            "Örn. post-apokaliptik, zaman yolculuğu...|".to_string()
        } else {
            "Örn. post-apokaliptik, zaman yolculuğu...".to_string()
        }
    } else if topic_focused {
        format!("{}|", app.discover_custom_topic)
    } else {
        app.discover_custom_topic.clone()
    };

    let body = div()
        .p(px(4.0))
        .flex()
        .flex_col()
        .gap(t.s(8.0))
        // Top compact inline custom topic search input
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .id("pop-disc-topic-input")
                        .flex_1()
                        .min_w_0()
                        .h(t.s(34.0))
                        .px(t.s(10.0))
                        .rounded(px(8.0))
                        .bg(t.bg_base)
                        .border_1()
                        .border_color(if topic_focused {
                            t.border_focus
                        } else {
                            t.border_subtle
                        })
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.focus_input(ActiveInput::DiscoverTopic, window, cx);
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(7.0))
                                .child(icon_search_glass(
                                    t.s(12.5),
                                    if topic_focused {
                                        t.text_primary
                                    } else {
                                        t.text_muted
                                    },
                                ))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(t.s(12.0))
                                        .text_color(if app.discover_custom_topic.is_empty() {
                                            t.text_muted
                                        } else {
                                            t.text_primary
                                        })
                                        .child(input_display),
                                ),
                        )
                        .when(topic_has_text, |el| {
                            el.child(
                                div()
                                    .id("pop-disc-topic-clear")
                                    .w(px(20.0))
                                    .h(px(20.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.discover_custom_topic.clear();
                                        cx.notify();
                                    }))
                                    .child(icon_close(t.s(9.5), t.text_muted)),
                            )
                        }),
                )
                .child(
                    div()
                        .id("pop-disc-topic-submit")
                        .h(t.s(34.0))
                        .px(t.s(11.0))
                        .rounded(px(8.0))
                        .bg(if topic_has_text {
                            t.cta_bg
                        } else {
                            t.bg_control
                        })
                        .border_1()
                        .border_color(if topic_has_text {
                            t.cta_bg
                        } else {
                            t.border_hairline
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(t.s(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if topic_has_text {
                            t.cta_text
                        } else {
                            t.text_secondary
                        })
                        .cursor_pointer()
                        .hover(move |s| {
                            if topic_has_text {
                                s.bg(cta_hover)
                            } else {
                                s.bg(hover_bg)
                            }
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.apply_discover_custom_topic(cx);
                        }))
                        .child("Ara"),
                ),
        )
        // Tümü + 2-column grid of all 16 curated Turkish themes
        .child(
            div()
                .pt(px(6.0))
                .border_t_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(render_popover_item(
                    "pop-theme-all",
                    "Tümü",
                    all_selected,
                    t,
                    |this, _, _, cx| {
                        this.clear_discover_topic(cx);
                        this.close_dropdown(cx);
                    },
                    cx,
                ))
                .child(
                    div()
                        .px(t.s(10.0))
                        .pt(px(4.0))
                        .pb(px(2.0))
                        .text_size(t.s(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_muted)
                        .child("TEMALAR"),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(4.0))
                        .children(DiscoverTheme::ALL.iter().map(|&theme| {
                            let selected = app.discover_theme == Some(theme);
                            div().w(t.s(200.0)).child(render_popover_item(
                                format!("pop-theme-{}", theme.id_str()),
                                theme.label_tr(),
                                selected,
                                t,
                                move |this, _, _, cx| {
                                    this.select_discover_theme(Some(theme), cx);
                                    this.close_dropdown(cx);
                                },
                                cx,
                            ))
                        })),
                ),
        )
        .into_any_element();

    render_popover_menu("pop-disc-theme-menu", t.s(430.0), false, t, body, cx)
}

/// Combined floating `Filtreler` popover housing server-side Dönem/Yıl, Minimum IMDb,
/// and İzlediklerimi Gizle in three clean hairline-separated sections (zero exposed pill wall!).
fn render_discover_filters_popover(
    app: &AetherApp,
    active_count: usize,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let hover_bg = t.bg_surface_hover;
    let text_primary = t.text_primary;
    let hide_on = app.discover_filter.hide_completed;

    let body = div()
        .p(t.s(6.0))
        .flex()
        .flex_col()
        .gap(t.s(12.0))
        // Section 1: Dönem / Yıl (2-column clean checklist)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .px(px(4.0))
                        .text_size(t.s(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_muted)
                        .child("DÖNEM"),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(4.0))
                        .children(DiscoverYearRange::ALL.iter().map(|&yr| {
                            let selected = app.discover_filter.year_range == yr;
                            let lbl = if yr == DiscoverYearRange::All {
                                "Tümü"
                            } else {
                                yr.label_tr()
                            };
                            div().w(t.s(144.0)).child(render_popover_item(
                                format!("pop-yr-{:?}", yr),
                                lbl,
                                selected,
                                t,
                                move |this, _, _, cx| {
                                    this.select_discover_year_range(yr, cx);
                                },
                                cx,
                            ))
                        })),
                ),
        )
        // Section 2: Minimum IMDb (clean 5-cell rectangular selector)
        .child(
            div()
                .pt(t.s(10.0))
                .border_t_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .px(px(4.0))
                        .text_size(t.s(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_muted)
                        .child("MİNİMUM IMDb"),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .children(
                            [
                                ("Tümü", None),
                                ("7.0+", Some(7.0f32)),
                                ("7.5+", Some(7.5f32)),
                                ("8.0+", Some(8.0f32)),
                                ("8.5+", Some(8.5f32)),
                            ]
                            .into_iter()
                            .map(|(lbl, val)| {
                                let selected = app.discover_filter.min_imdb == val;
                                div()
                                    .id(SharedString::from(format!("pop-imdb-{lbl}")))
                                    .flex_1()
                                    .h(t.s(30.0))
                                    .rounded(px(6.0))
                                    .bg(if selected {
                                        t.cta_bg
                                    } else {
                                        t.bg_control
                                    })
                                    .border_1()
                                    .border_color(if selected {
                                        t.cta_bg
                                    } else {
                                        t.border_hairline
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(t.s(11.5))
                                    .font_weight(if selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(if selected {
                                        t.cta_text
                                    } else {
                                        t.text_secondary
                                    })
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        if selected {
                                            s
                                        } else {
                                            s.bg(hover_bg)
                                        }
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.select_discover_min_imdb(val, cx);
                                    }))
                                    .child(lbl)
                            }),
                        ),
                ),
        )
        // Section 3: İzlediklerimi Gizle toggle row
        .child(
            div()
                .pt(t.s(10.0))
                .border_t_1()
                .border_color(t.border_hairline)
                .child(
                    div()
                        .id("pop-disc-hide-completed")
                        .w_full()
                        .h(t.s(34.0))
                        .px(px(6.0))
                        .rounded(px(7.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_discover_hide_completed(cx);
                        }))
                        .child(
                            div()
                                .text_size(t.s(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_primary)
                                .child("İzlediklerimi Gizle"),
                        )
                        // Minimal toggle switch
                        .child(
                            div()
                                .w(px(32.0))
                                .h(px(18.0))
                                .p(px(2.0))
                                .rounded_full()
                                .bg(if hide_on {
                                    t.cta_bg
                                } else {
                                    rgba(0xffffff22)
                                })
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_end()
                                .when(!hide_on, |s| s.justify_start())
                                .child(
                                    div()
                                        .w(px(14.0))
                                        .h(px(14.0))
                                        .rounded_full()
                                        .bg(if hide_on {
                                            t.cta_text
                                        } else {
                                            t.text_primary
                                        }),
                                ),
                        ),
                ),
        )
        // Optional Reset footer when any filter is active
        .when(active_count > 0, |el| {
            el.child(
                div()
                    .pt(t.s(8.0))
                    .border_t_1()
                    .border_color(t.border_hairline)
                    .flex()
                    .flex_row()
                    .justify_between()
                    .items_center()
                    .px(px(4.0))
                    .child(
                        div()
                            .id("pop-filters-reset")
                            .text_size(t.s(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_muted)
                            .cursor_pointer()
                            .hover(move |s| s.text_color(text_primary))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.clear_discover_extra_filters(cx);
                            }))
                            .child("Filtreleri Sıfırla"),
                    )
                    .child(
                        div()
                            .id("pop-filters-done")
                            .text_size(t.s(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_primary)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_dropdown(cx);
                            }))
                            .child("Tamam"),
                    ),
            )
        })
        .into_any_element();

    render_popover_menu("pop-disc-filters-menu", t.s(336.0), true, t, body, cx)
}
