use gpui::{div, prelude::*, px, rgba, AnyElement, Context, FontWeight, ScrollEvent, SharedString};

use crate::api::discover::DiscoverTheme;
use crate::api::stremio::{DiscoverSort, DiscoverYearRange};
use crate::app::{ActiveInput, AetherApp, DiscoverCatalogSource, OpenDropdown};
use crate::ui::home::render_skeleton_row_responsive;
use crate::ui::theme::ThemeTokens;
use crate::ui::{
    compute_responsive_grid_columns, compute_responsive_poster_card_size, format_tr_number,
    icon_search_glass, icon_shuffle, render_active_filter_chip, render_cinema_poster_card_sized,
    render_dropdown_trigger, render_popover_item, render_popover_menu, render_pro_text_input,
    render_text_tab, truncate_words, ProTextInputSpec,
};

/// Overscan rows kept mounted above and below the visible Discover viewport to keep 120Hz scrolling
/// buttery while staying far below the 260-image GPU LRU texture cap.
const DISCOVER_VIRTUAL_OVERSCAN_ROWS: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq)]
struct DiscoverVirtualWindow {
    first_row: usize,
    last_row: usize,
    top_spacer_px: f32,
    bottom_spacer_px: f32,
}

fn compute_discover_virtual_window(
    total_items: usize,
    cols: usize,
    scroll_y: f32,
    viewport_h: f32,
    row_stride: f32,
    overscan: usize,
) -> Option<DiscoverVirtualWindow> {
    if total_items == 0 || cols == 0 || !row_stride.is_finite() || row_stride <= 1.0 {
        return None;
    }
    let total_rows = total_items.div_ceil(cols);
    let safe_scroll = if scroll_y.is_finite() {
        scroll_y.max(0.0)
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
    Some(DiscoverVirtualWindow {
        first_row,
        last_row,
        top_spacer_px,
        bottom_spacer_px,
    })
}

#[derive(Clone, Copy)]
enum QuickMoodAction {
    Mood {
        mood_id: &'static str,
        app_mood_label: &'static str,
    },
    Theme(DiscoverTheme),
}

struct QuickMoodPreset {
    id: &'static str,
    label: &'static str,
    action: QuickMoodAction,
}

/// Calm 1-row Quick Mood / Theme Strip presets wired cleanly to `apply_discover_mood` and `DiscoverTheme`.
const DISCOVER_QUICK_MOODS: &[QuickMoodPreset] = &[
    QuickMoodPreset {
        id: "imdb8",
        label: "IMDb 8+ Başyapıtlar",
        action: QuickMoodAction::Mood {
            mood_id: "imdb8",
            app_mood_label: "IMDb 8+ Başyapıtlar",
        },
    },
    QuickMoodPreset {
        id: "new",
        label: "Yeni Çıkanlar",
        action: QuickMoodAction::Mood {
            mood_id: "new",
            app_mood_label: "Yeni Çıkanlar",
        },
    },
    QuickMoodPreset {
        id: "post-apoc",
        label: "Post-Apokaliptik",
        action: QuickMoodAction::Theme(DiscoverTheme::PostApocalyptic),
    },
    QuickMoodPreset {
        id: "dark",
        label: "Karanlık Gerilim",
        action: QuickMoodAction::Mood {
            mood_id: "dark",
            app_mood_label: "Karanlık Gerilim",
        },
    },
    QuickMoodPreset {
        id: "scifi",
        label: "Bilim Kurgu",
        action: QuickMoodAction::Mood {
            mood_id: "scifi",
            app_mood_label: "Uzay & Bilim Kurgu",
        },
    },
    QuickMoodPreset {
        id: "action",
        label: "Hızlı Aksiyon",
        action: QuickMoodAction::Mood {
            mood_id: "action",
            app_mood_label: "Hızlı Aksiyon",
        },
    },
    QuickMoodPreset {
        id: "binge",
        label: "Dizi Maratonu",
        action: QuickMoodAction::Mood {
            mood_id: "binge",
            app_mood_label: "Binge-Watch Diziler",
        },
    },
    QuickMoodPreset {
        id: "anim",
        label: "Animasyon",
        action: QuickMoodAction::Mood {
            mood_id: "anim",
            app_mood_label: "Animasyon",
        },
    },
];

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
    let cols = compute_responsive_grid_columns(app.viewport_width_px, t).max(1);
    let (card_w, poster_h) = compute_responsive_poster_card_size(app.viewport_width_px, t);
    let is_compact_toolbar = app.viewport_width_px < 1380.0;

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
    let cta_hover = t.cta_bg_hover;
    let border_strong = t.border_strong;
    let text_primary = t.text_primary;

    div()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        // 1. Sticky Responsive Header Toolbar (wraps cleanly at 1280px, OUTSIDE smooth-scroll so popovers NEVER clip!)
        .child(
            div()
                .flex_shrink_0()
                .w_full()
                .min_h(t.s(48.0))
                .px(t.s(28.0))
                .py(t.s(6.0))
                .border_b_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_x(t.s(14.0))
                .gap_y(t.s(8.0))
                // Left: Quiet title + Borderless Text Tabs (Filmler | Diziler | Tümü) + live count
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(16.0))
                        .min_w_0()
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(t.s(19.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_primary)
                                .child("Keşfet"),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(12.0))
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
                                .flex_shrink_0()
                                .text_size(t.s(11.5))
                                .text_color(t.text_muted)
                                .child(count_text),
                        ),
                )
                // Right: 5 Quiet 34px Dropdown Triggers + Refined Filter-Aware "Ne İzlesem?" Trigger
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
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
                                        !is_compact_toolbar,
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
                        // Refined Filter-Aware "Ne İzlesem?" Trigger -> picks exclusively from active filters!
                        .child(
                            div()
                                .id("disc-random-preview-btn")
                                .flex_shrink_0()
                                .h(t.s(34.0))
                                .px(t.s(12.0))
                                .rounded(px(8.0))
                                .bg(rgba(0xffffff0a))
                                .border_1()
                                .border_color(t.border_subtle)
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .text_size(t.s(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_primary)
                                .cursor_pointer()
                                .hover(move |s| {
                                    s.bg(hover_control)
                                        .border_color(border_strong)
                                        .text_color(text_primary)
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.close_dropdown(cx);
                                    this.open_random_preview(cx);
                                }))
                                .child(icon_shuffle(t.s(13.0), t.text_primary))
                                .child("Ne İzlesem?"),
                        ),
                ),
        )
        // 1b. Sleek 1-Row Quick Mood / Theme Strip (compact, calm, flex-wraps cleanly on 1280px)
        .child(
            div()
                .flex_shrink_0()
                .w_full()
                .px(t.s(28.0))
                .py(t.s(7.0))
                .border_b_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(t.s(6.0))
                .children(DISCOVER_QUICK_MOODS.iter().map(|preset| {
                    let is_active = match preset.action {
                        QuickMoodAction::Mood { app_mood_label, .. } => {
                            app.discover_mood.as_deref() == Some(app_mood_label)
                        }
                        QuickMoodAction::Theme(theme) => app.discover_theme == Some(theme),
                    };
                    let action = preset.action;
                    div()
                        .id(SharedString::from(format!("disc-mood-{}", preset.id)))
                        .flex_shrink_0()
                        .h(t.s(27.0))
                        .px(t.s(10.5))
                        .rounded(px(7.0))
                        .bg(if is_active {
                            t.cta_bg
                        } else {
                            t.bg_control
                        })
                        .border_1()
                        .border_color(if is_active {
                            t.cta_bg
                        } else {
                            t.border_hairline
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(t.s(11.5))
                        .font_weight(if is_active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if is_active {
                            t.cta_text
                        } else {
                            t.text_secondary
                        })
                        .cursor_pointer()
                        .hover(move |s| {
                            if is_active {
                                s.bg(cta_hover)
                            } else {
                                s.bg(hover_control)
                                    .border_color(border_strong)
                                    .text_color(text_primary)
                            }
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.close_dropdown(cx);
                            match action {
                                QuickMoodAction::Mood { mood_id, .. } => {
                                    if is_active {
                                        this.reset_discover_filters(cx);
                                    } else {
                                        this.apply_discover_mood(mood_id, cx);
                                    }
                                }
                                QuickMoodAction::Theme(theme) => {
                                    if is_active {
                                        this.clear_discover_topic(cx);
                                    } else {
                                        this.select_discover_theme(Some(theme), cx);
                                    }
                                }
                            }
                        }))
                        .child(preset.label)
                })),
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
                        } else if filtered_items.is_empty() && app.discover_error.is_some() {
                            let err_msg = truncate_words(
                                app.discover_error.as_deref().unwrap_or_default().trim(),
                                220,
                            );
                            div()
                                .w_full()
                                .py(t.s(56.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    div()
                                        .w_full()
                                        .max_w(t.s(520.0))
                                        .px(t.s(24.0))
                                        .py(t.s(22.0))
                                        .rounded(t.panel_radius())
                                        .bg(t.status_err_bg)
                                        .border_1()
                                        .border_color(t.border_subtle)
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .gap(t.s(10.0))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(8.0))
                                                .child(
                                                    div()
                                                        .w(px(7.0))
                                                        .h(px(7.0))
                                                        .rounded_full()
                                                        .bg(t.status_err),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(t.s(15.0))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(t.text_primary)
                                                        .child("Keşfet kataloğu yüklenemedi"),
                                                ),
                                        )
                                        .when(!err_msg.is_empty(), |col| {
                                            col.child(
                                                div()
                                                    .text_center()
                                                    .text_size(t.s(12.5))
                                                    .line_height(t.s(18.5))
                                                    .text_color(t.text_secondary)
                                                    .child(err_msg),
                                            )
                                        })
                                        .child(
                                            div()
                                                .mt(t.s(6.0))
                                                .flex()
                                                .flex_row()
                                                .flex_wrap()
                                                .items_center()
                                                .justify_center()
                                                .gap(t.s(8.0))
                                                .child(
                                                    div()
                                                        .id("disc-error-retry-btn")
                                                        .h(t.s(36.0))
                                                        .px(t.s(18.0))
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
                                                            this.retry_discover_fetch(cx);
                                                        }))
                                                        .child("Yeniden Dene"),
                                                )
                                                .when(has_active_chips, |row| {
                                                    row.child(
                                                        div()
                                                            .id("disc-error-reset-btn")
                                                            .h(t.s(36.0))
                                                            .px(t.s(15.0))
                                                            .rounded(t.pill_radius())
                                                            .bg(t.bg_control)
                                                            .border_1()
                                                            .border_color(t.border_subtle)
                                                            .text_color(t.text_primary)
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .text_size(t.s(12.0))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .cursor_pointer()
                                                            .hover(move |s| s.bg(hover_control))
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.reset_discover_filters(cx);
                                                                },
                                                            ))
                                                            .child("Filtreleri Sıfırla"),
                                                    )
                                                }),
                                        ),
                                )
                                .into_any_element()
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
                                        .hover(move |s| s.bg(cta_hover))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.reset_discover_filters(cx);
                                        }))
                                        .child("Filtreleri Temizle"),
                                )
                                .into_any_element()
                        } else {
                            // Viewport Row Virtualization: mounts ONLY visible rows + 2-row overscan
                            // so 100+ Discover cards never thrash the 260-image GPU texture LRU!
                            let handle = app.discover_scroll.handle();
                            let raw_scroll_y = (-handle.offset().y.as_f32()).max(0.0);
                            let top_pad_px = t.s(20.0).as_f32();
                            let grid_scroll_y = (raw_scroll_y - top_pad_px).max(0.0);
                            let handle_vp_h = handle.bounds().size.height.as_f32();
                            let viewport_h = if handle_vp_h.is_finite() && handle_vp_h > 64.0 {
                                handle_vp_h
                            } else if app.viewport_height_px.is_finite()
                                && app.viewport_height_px > 200.0
                            {
                                app.viewport_height_px
                            } else {
                                900.0
                            };

                            let card_height = poster_h.as_f32() + (48.0 * t.factor).round();
                            let row_gap = (24.0 * t.factor).round();
                            let row_stride = card_height + row_gap;
                            let col_gap = t.s(16.0);

                            let window = compute_discover_virtual_window(
                                filtered_items.len(),
                                cols,
                                grid_scroll_y,
                                viewport_h,
                                row_stride,
                                DISCOVER_VIRTUAL_OVERSCAN_ROWS,
                            );

                            let mut grid_col = div().w_full().flex().flex_col();
                            if let Some(win) = window {
                                if win.top_spacer_px > 0.0 {
                                    grid_col = grid_col.child(
                                        div()
                                            .w_full()
                                            .h(px(win.top_spacer_px))
                                            .flex_shrink_0(),
                                    );
                                }
                                for row_idx in win.first_row..=win.last_row {
                                    let start = row_idx * cols;
                                    let end = (start + cols).min(filtered_items.len());
                                    if start >= end {
                                        break;
                                    }
                                    grid_col = grid_col.child(
                                        div()
                                            .id(SharedString::from(format!("disc-vrow-{row_idx}")))
                                            .w_full()
                                            .h(px(row_stride))
                                            .flex_shrink_0()
                                            .flex()
                                            .flex_row()
                                            .items_start()
                                            .gap(col_gap)
                                            .children(
                                                filtered_items[start..end].iter().enumerate().map(
                                                    |(col_offset, item)| {
                                                        let idx = start + col_offset;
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
                                                ),
                                            ),
                                    );
                                }
                                if win.bottom_spacer_px > 0.0 {
                                    grid_col = grid_col.child(
                                        div()
                                            .w_full()
                                            .h(px(win.bottom_spacer_px))
                                            .flex_shrink_0(),
                                    );
                                }
                            }

                            div()
                                .flex()
                                .flex_col()
                                .gap(t.s(20.0))
                                .child(grid_col)
                                .when_some(app.discover_error.as_ref(), |el, err| {
                                    let err_msg = truncate_words(err.trim(), 160);
                                    el.child(
                                        div()
                                            .w_full()
                                            .px(t.s(14.0))
                                            .py(t.s(10.0))
                                            .rounded(t.card_radius())
                                            .bg(t.status_err_bg)
                                            .border_1()
                                            .border_color(t.border_subtle)
                                            .flex()
                                            .flex_row()
                                            .flex_wrap()
                                            .items_center()
                                            .justify_between()
                                            .gap(t.s(10.0))
                                            .child(
                                                div()
                                                    .text_size(t.s(12.0))
                                                    .text_color(t.text_primary)
                                                    .child(format!(
                                                        "Ek içerikler yüklenemedi: {err_msg}"
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .id("disc-inline-error-retry")
                                                    .h(t.s(30.0))
                                                    .px(t.s(12.0))
                                                    .rounded(px(7.0))
                                                    .bg(t.cta_bg)
                                                    .text_color(t.cta_text)
                                                    .flex()
                                                    .items_center()
                                                    .text_size(t.s(11.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .cursor_pointer()
                                                    .hover(move |s| s.bg(cta_hover))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.retry_discover_fetch(cx);
                                                    }))
                                                    .child("Yeniden Dene"),
                                            ),
                                    )
                                })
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
                    render_pro_text_input(
                        ProTextInputSpec::new(
                            "pop-disc-topic-input",
                            ActiveInput::DiscoverTopic,
                            &app.discover_custom_topic,
                            "Örn. post-apokaliptik, zaman yolculuğu...",
                            app,
                            t,
                        )
                        .height(t.s(34.0))
                        .radius(px(8.0))
                        .font_size(t.s(12.0))
                        .px_pad(t.s(10.0))
                        .bg(t.bg_base)
                        .bg_focused(t.bg_base)
                        .border(t.border_subtle)
                        .leading_icon(icon_search_glass(
                            t.s(12.5),
                            if topic_focused {
                                t.text_primary
                            } else {
                                t.text_muted
                            },
                        ))
                        .show_clear_button(true)
                        .close_dropdown_on_focus(false),
                        t,
                        cx,
                    )
                    .flex_1()
                    .min_w_0(),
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

#[cfg(test)]
mod tests {
    use super::compute_discover_virtual_window;

    #[test]
    fn discover_virtual_window_bounds_mounted_cards_and_preserves_total_height() {
        let total_items: usize = 200;
        let cols: usize = 8;
        let total_rows = total_items.div_ceil(cols); // 25
        let stride = 359.0;

        // Top of page
        let top = compute_discover_virtual_window(total_items, cols, 0.0, 900.0, stride, 2)
            .expect("window");
        assert_eq!(top.first_row, 0);
        assert_eq!(top.last_row, 5);
        assert_eq!(top.top_spacer_px, 0.0);
        let mounted_top = top.last_row - top.first_row + 1;
        assert!(mounted_top * cols < 100);
        assert!(
            ((top.top_spacer_px + mounted_top as f32 * stride + top.bottom_spacer_px)
                - (total_rows as f32 * stride))
                .abs()
                < 0.01
        );

        // Mid-scroll
        let mid = compute_discover_virtual_window(total_items, cols, 4200.0, 900.0, stride, 2)
            .expect("window");
        assert_eq!(mid.first_row, 9);
        assert_eq!(mid.last_row, 17);
        let mounted_mid = mid.last_row - mid.first_row + 1;
        assert!(mounted_mid * cols < 120);
        assert!(
            ((mid.top_spacer_px + mounted_mid as f32 * stride + mid.bottom_spacer_px)
                - (total_rows as f32 * stride))
                .abs()
                < 0.01
        );

        // Empty list
        assert!(compute_discover_virtual_window(0, cols, 0.0, 900.0, stride, 2).is_none());
    }
}
