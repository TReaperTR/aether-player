use gpui::{
    div, img, linear_color_stop, linear_gradient, prelude::*, px, rgba, AnyElement, Context,
    FontWeight, MouseButton, ObjectFit, Pixels, ScrollEvent, SharedString,
};

use crate::api::discover::DiscoverTheme;
use crate::api::stremio::{
    metahub_background_url, metahub_poster_url, DiscoverSort, DiscoverYearRange, MetaSummary,
    SearchPersonHit,
};
use crate::app::{ActiveInput, AetherApp, OpenDropdown, SearchTypeFilter};
use crate::core::translate::decode_html_entities;
use crate::ui::home::render_skeleton_row_responsive;
use crate::ui::theme::ThemeTokens;
use crate::ui::{
    compute_responsive_grid_columns, compute_responsive_poster_card_size, format_runtime_tr,
    icon_arrow_right, icon_check, icon_chevron, icon_close, icon_film_reel, icon_plus,
    icon_search_glass, localize_genre_tr, render_cinema_poster_card_sized, render_dropdown_trigger,
    render_horizontal_scroll_rail, render_popover_item, render_popover_menu, render_pro_text_input,
    render_text_tab, sanitize_synopsis_source, truncate_words, ProTextInputSpec,
};

fn search_people_strip_limit(filter: SearchTypeFilter) -> Option<usize> {
    match filter {
        SearchTypeFilter::All => Some(8),
        SearchTypeFilter::People => Some(16),
        SearchTypeFilter::Movies | SearchTypeFilter::Series => None,
    }
}

enum QuickExploreAction {
    Theme {
        theme: DiscoverTheme,
        media_type: &'static str,
    },
    Preset {
        media_type: &'static str,
        catalog_id: &'static str,
        genre: &'static str,
        min_imdb: Option<f32>,
        year_range: DiscoverYearRange,
        sort: DiscoverSort,
    },
}

struct QuickExploreShortcut {
    id: &'static str,
    title: &'static str,
    subtitle: &'static str,
    action: QuickExploreAction,
}

const QUICK_EXPLORE_SHORTCUTS: &[QuickExploreShortcut] = &[
    QuickExploreShortcut {
        id: "qs-post-apocalyptic",
        title: "Post-Apokaliptik & Distopya",
        subtitle: "Çorak dünyalar, hayatta kalma ve yeni düzen",
        action: QuickExploreAction::Theme {
            theme: DiscoverTheme::PostApocalyptic,
            media_type: "all",
        },
    },
    QuickExploreShortcut {
        id: "qs-time-travel",
        title: "Zaman Yolculuğu & Bilim Kurgu",
        subtitle: "Zaman döngüleri, paradokslar ve gelecek",
        action: QuickExploreAction::Theme {
            theme: DiscoverTheme::TimeTravel,
            media_type: "all",
        },
    },
    QuickExploreShortcut {
        id: "qs-imdb8",
        title: "IMDb 8+ Başyapıtlar",
        subtitle: "Eleştirmen ve izleyici seçkisi",
        action: QuickExploreAction::Preset {
            media_type: "movie",
            catalog_id: "imdbRating",
            genre: "",
            min_imdb: Some(8.0),
            year_range: DiscoverYearRange::All,
            sort: DiscoverSort::ImdbDesc,
        },
    },
    QuickExploreShortcut {
        id: "qs-new",
        title: "2025–2026 Yeni Çıkanlar",
        subtitle: "En yeni film ve diziler",
        action: QuickExploreAction::Preset {
            media_type: "all",
            catalog_id: "year",
            genre: "",
            min_imdb: None,
            year_range: DiscoverYearRange::Recent2025_2026,
            sort: DiscoverSort::NewestDesc,
        },
    },
    QuickExploreShortcut {
        id: "qs-psych-thriller",
        title: "Psikolojik Gerilim & Gizem",
        subtitle: "Zihin oyunları, ters köşeler ve gerilim",
        action: QuickExploreAction::Theme {
            theme: DiscoverTheme::PsychThriller,
            media_type: "all",
        },
    },
    QuickExploreShortcut {
        id: "qs-crime-mafia",
        title: "Mafya & Suç Dizileri",
        subtitle: "Karteller, yeraltı aileleri ve güç savaşları",
        action: QuickExploreAction::Theme {
            theme: DiscoverTheme::CrimeMafia,
            media_type: "series",
        },
    },
];

/// Computes pixel-flush 3-column discovery card width across 1440px, 1920px, 2048px, and 2560px screens.
fn compute_shortcut_card_width(viewport_w: f32, t: &ThemeTokens) -> gpui::Pixels {
    let effective_vw = if viewport_w.is_finite() && viewport_w >= 400.0 {
        viewport_w
    } else {
        1440.0
    };
    let sidebar_w = (204.0 * t.factor).round();
    let horiz_pad = 2.0 * (28.0 * t.factor).round();
    let gap = (14.0 * t.factor).round();
    let avail = (effective_vw - sidebar_w - horiz_pad).max(320.0);
    let cols = if avail >= 960.0 {
        3.0
    } else if avail >= 600.0 {
        2.0
    } else {
        1.0
    };
    px(((avail - 2.0 - gap * (cols - 1.0)) / cols)
        .floor()
        .max(260.0))
}

/// Renders the Apple TV+ x Linear x Raycast Instant Search Hub (`Route::Search`):
/// - 52px Raycast x Apple TV+ Hero Search Bar via `render_pro_text_input` + `Ara` submit CTA
/// - Quiet 1-line inline filter dropdowns (`Tip`, `IMDb`, `Sırala`) + non-blocking Stage-2 hint
/// - Zero-state: 1-click Recent Search chips + 3x2 responsive discovery cards + flush trending row
/// - Live results: Concept bar + `Kişiler` strip + 3-layer OLED Spotlight #1 + keyboard-navigable grids
pub fn render_search(app: &AetherApp, t: &ThemeTokens, cx: &mut Context<AetherApp>) -> AnyElement {
    let query = app.search_query.trim();
    let has_query = !query.is_empty();
    let search_focused = app.active_input == ActiveInput::TopSearch;
    let cta_hover = t.cta_bg_hover;
    let hover_control = t.bg_control_hover;
    let text_secondary = t.text_secondary;

    let filtered = if !has_query {
        &[][..]
    } else {
        app.filtered_search_items()
    };

    let imdb_open = app.open_dropdown == OpenDropdown::SearchImdb;
    let sort_open = app.open_dropdown == OpenDropdown::SearchSort;

    let imdb_label = match app.search_min_imdb {
        Some(v) => format!("{v:.1}+"),
        None => "Tümü".to_string(),
    };
    let sort_label = match app.search_sort {
        DiscoverSort::Recommended => "En İlgili",
        other => other.label_tr(),
    };

    let hero_search_bar = render_pro_text_input(
        ProTextInputSpec::new(
            "search-hub-input-box",
            ActiveInput::TopSearch,
            &app.search_query,
            "Film, dizi, oyuncu veya konu ara...",
            app,
            t,
        )
        .height(t.s(52.0))
        .radius(px(12.0))
        .font_size(t.s(15.0))
        .px_pad(t.s(16.0))
        .bg(t.bg_elevated)
        .bg_focused(t.bg_surface)
        .leading_icon(icon_search_glass(
            t.s(16.0),
            if search_focused {
                t.text_primary
            } else {
                t.text_muted
            },
        ))
        .show_clear_button(true)
        .close_dropdown_on_focus(true),
        t,
        cx,
    )
    .w_full()
    .pr(t.s(9.0))
    .child(
        div()
            .id("search-hub-submit-btn")
            .flex_shrink_0()
            .h(t.s(34.0))
            .px(t.s(15.0))
            .rounded(px(8.0))
            .flex()
            .items_center()
            .justify_center()
            .text_size(t.s(12.5))
            .cursor_pointer()
            .when(has_query, |el| {
                el.bg(t.cta_bg)
                    .text_color(t.cta_text)
                    .font_weight(FontWeight::SEMIBOLD)
                    .hover(move |s| s.bg(cta_hover))
            })
            .when(!has_query, |el| {
                el.bg(t.bg_control)
                    .border_1()
                    .border_color(t.border_hairline)
                    .text_color(t.text_muted)
                    .font_weight(FontWeight::MEDIUM)
                    .hover(move |s| s.bg(hover_control).text_color(text_secondary))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.trigger_search_immediate(cx);
                }),
            )
            .child("Ara"),
    );

    div()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        // Sticky 52px Hero Search Header + Quiet 1-Line Dropdown Controls (OUTSIDE scroll so menus never clip)
        .child(
            div()
                .flex_shrink_0()
                .w_full()
                .px(t.s(28.0))
                .pt(t.s(16.0))
                .pb(t.s(12.0))
                .border_b_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_col()
                .gap(t.s(12.0))
                .child(hero_search_bar)
                // Quiet 1-line Filter Bar: 1-Click Type Tabs left, IMDb & Sırala dropdowns + count right
                .when(has_query, |el| {
                    let show_bg_status = app.search_stage2_loading
                        || (app.search_loading
                            && (!filtered.is_empty() || !app.search_people.is_empty()));
                    let status_label = if app.search_stage2_loading {
                        "Ek kaynaklar taranıyor..."
                    } else {
                        "Güncelleniyor..."
                    };
                    let total_hits = filtered.len() + app.search_people.len();
                    let is_people_tab = app.search_type_filter == SearchTypeFilter::People;

                    el.child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_x(t.s(14.0))
                            .gap_y(t.s(8.0))
                            // Left: 4 crisp borderless 1-click type tabs (Tümü | Filmler | Diziler | Kişiler)
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(t.s(14.0))
                                    .children(SearchTypeFilter::ALL.iter().copied().map(|tf| {
                                        let active = app.search_type_filter == tf;
                                        let count = if tf == SearchTypeFilter::People
                                            && !app.search_people.is_empty()
                                        {
                                            Some(app.search_people.len())
                                        } else {
                                            None
                                        };
                                        render_text_tab(
                                            format!("search-tab-{:?}", tf),
                                            tf.label_tr(),
                                            count,
                                            active,
                                            t,
                                            move |this, _, _, cx| {
                                                this.close_dropdown(cx);
                                                this.set_search_type_filter(tf, cx);
                                            },
                                            cx,
                                        )
                                    })),
                            )
                            // Right: IMDb & Sırala dropdowns + status + result count
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(t.s(8.0))
                                    // IMDb dropdown
                                    .child(
                                        div()
                                            .relative()
                                            .child(render_dropdown_trigger(
                                                "search-dd-imdb",
                                                Some("IMDb:"),
                                                imdb_label,
                                                None,
                                                imdb_open,
                                                app.search_min_imdb.is_some(),
                                                t,
                                                |this, _, _, cx| {
                                                    this.toggle_dropdown(
                                                        OpenDropdown::SearchImdb,
                                                        cx,
                                                    );
                                                },
                                                cx,
                                            ))
                                            .when(imdb_open, |mel| {
                                                let body = div()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(2.0))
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
                                                            let selected =
                                                                app.search_min_imdb == val;
                                                            render_popover_item(
                                                                format!("pop-simdb-{lbl}"),
                                                                lbl,
                                                                selected,
                                                                t,
                                                                move |this, _, _, cx| {
                                                                    this.search_min_imdb = val;
                                                                    this.close_dropdown(cx);
                                                                },
                                                                cx,
                                                            )
                                                        }),
                                                    )
                                                    .into_any_element();
                                                mel.child(render_popover_menu(
                                                    "pop-search-imdb",
                                                    t.s(160.0),
                                                    true,
                                                    t,
                                                    body,
                                                    cx,
                                                ))
                                            }),
                                    )
                                    // Sırala dropdown
                                    .child(
                                        div()
                                            .relative()
                                            .child(render_dropdown_trigger(
                                                "search-dd-sort",
                                                Some("Sırala:"),
                                                sort_label,
                                                None,
                                                sort_open,
                                                app.search_sort != DiscoverSort::Recommended,
                                                t,
                                                |this, _, _, cx| {
                                                    this.toggle_dropdown(
                                                        OpenDropdown::SearchSort,
                                                        cx,
                                                    );
                                                },
                                                cx,
                                            ))
                                            .when(sort_open, |mel| {
                                                let body = div()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(2.0))
                                                    .children(
                                                        [
                                                            ("En İlgili", DiscoverSort::Recommended),
                                                            ("IMDb ↓", DiscoverSort::ImdbDesc),
                                                            ("En Yeni", DiscoverSort::NewestDesc),
                                                            ("A–Z", DiscoverSort::TitleAsc),
                                                        ]
                                                        .into_iter()
                                                        .map(|(lbl, srt)| {
                                                            let selected = app.search_sort == srt;
                                                            render_popover_item(
                                                                format!("pop-ssort-{:?}", srt),
                                                                lbl,
                                                                selected,
                                                                t,
                                                                move |this, _, _, cx| {
                                                                    this.search_sort = srt;
                                                                    this.close_dropdown(cx);
                                                                },
                                                                cx,
                                                            )
                                                        }),
                                                    )
                                                    .into_any_element();
                                                mel.child(render_popover_menu(
                                                    "pop-search-sort",
                                                    t.s(180.0),
                                                    true,
                                                    t,
                                                    body,
                                                    cx,
                                                ))
                                            }),
                                    )
                                    .when(show_bg_status, |sel| {
                                        sel.child(
                                            div()
                                                .pl(t.s(4.0))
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
                                                        .text_size(t.s(11.5))
                                                        .text_color(t.text_muted)
                                                        .child(status_label),
                                                ),
                                        )
                                    })
                                    .child(
                                        div()
                                            .pl(t.s(4.0))
                                            .text_size(t.s(12.0))
                                            .text_color(t.text_muted)
                                            .child(if app.search_loading && total_hits == 0 {
                                                "Aranıyor...".to_string()
                                            } else if is_people_tab {
                                                format!("{} kişi", app.search_people.len())
                                            } else {
                                                format!("{} sonuç", filtered.len())
                                            }),
                                    ),
                            ),
                    )
                }),
        )
        // Scrollable Body: Calm Zero-State OR Live Results
        .child(
            div()
                .id("search-hub-scroll-root")
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .overflow_hidden()
                .track_scroll(app.search_scroll.handle())
                .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                    if this.search_scroll.on_vertical_wheel(ev) {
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
                        .child(if query.is_empty() {
                            render_search_zero_state(app, t, cx)
                        } else {
                            render_search_live_results(app, query, filtered, t, cx)
                        }),
                ),
        )
        .into_any_element()
}

/// Calm Raycast x Apple TV+ Zero-State (NO 25-pill wall!):
/// 1. Quiet inline recent search list (only if non-empty)
/// 2. 6 clean visual discovery cards jumping to Discover presets
/// 3. Visual Trending poster row ready for 1-click Quick-Preview
fn render_search_zero_state(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let hover_bg = t.bg_surface_hover;
    let hover_border = t.border_strong;
    let text_primary = t.text_primary;
    let sc_card_w = compute_shortcut_card_width(app.viewport_width_px, t);
    let (card_w, poster_h) = compute_responsive_poster_card_size(app.viewport_width_px, t);
    let trend_cols = compute_responsive_grid_columns(app.viewport_width_px, t);

    div()
        .flex()
        .flex_col()
        .gap(t.s(28.0))
        // 1. Calm 1-Click Recent Search Chips (keeps ActiveInput::TopSearch active + inline X delete)
        .when(!app.config.recent_searches.is_empty(), |el| {
            el.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(t.s(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(t.s(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_muted)
                                    .child("SON ARAMALAR"),
                            )
                            .child(
                                div()
                                    .id("search-recent-clear-all")
                                    .text_size(t.s(11.5))
                                    .text_color(t.text_muted)
                                    .cursor_pointer()
                                    .hover(move |s| s.text_color(text_primary))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.clear_recent_searches(cx);
                                        }),
                                    )
                                    .child("Temizle"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .gap(t.s(8.0))
                            .children(app.config.recent_searches.iter().take(8).enumerate().map(
                                |(idx, term)| {
                                    let q_run = term.clone();
                                    let recent_q = term.clone();
                                    div()
                                        .id(SharedString::from(format!("search-recent-{idx}")))
                                        .h(t.s(34.0))
                                        .pl(t.s(11.0))
                                        .pr(t.s(6.0))
                                        .rounded(px(9.0))
                                        .bg(t.bg_elevated)
                                        .border_1()
                                        .border_color(t.border_hairline)
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(t.s(8.0))
                                        .cursor_pointer()
                                        .hover(move |s| {
                                            s.bg(hover_bg).border_color(hover_border)
                                        })
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.run_quick_search(q_run.clone(), cx);
                                                this.focus_input(
                                                    ActiveInput::TopSearch,
                                                    window,
                                                    cx,
                                                );
                                            }),
                                        )
                                        .child(icon_search_glass(t.s(12.0), t.text_muted))
                                        .child(
                                            div()
                                                .max_w(t.s(220.0))
                                                .text_size(t.s(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(t.text_primary)
                                                .truncate()
                                                .child(term.clone()),
                                        )
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "search-recent-del-{idx}"
                                                )))
                                                .flex_shrink_0()
                                                .w(t.s(20.0))
                                                .h(t.s(20.0))
                                                .rounded_full()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .hover(|s| s.bg(rgba(0xffffff1a)))
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(move |this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        this.remove_recent_search(&recent_q, cx);
                                                    }),
                                                )
                                                .child(icon_close(t.s(9.5), t.text_muted)),
                                        )
                                },
                            )),
                    ),
            )
        })
        // 2. Clean Visual Discovery Shortcuts (6 cards, calm hairline style)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(t.s(12.0))
                .child(
                    div()
                        .text_size(t.s(15.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_primary)
                        .child("Hızlı Keşif"),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap(t.s(14.0))
                        .children(QUICK_EXPLORE_SHORTCUTS.iter().map(|sc| {
                            let is_theme_action = match sc.action {
                                QuickExploreAction::Theme { theme, media_type } => {
                                    Ok((theme, media_type))
                                }
                                QuickExploreAction::Preset {
                                    media_type,
                                    catalog_id,
                                    genre,
                                    min_imdb,
                                    year_range,
                                    sort,
                                } => Err((media_type, catalog_id, genre, min_imdb, year_range, sort)),
                            };
                            div()
                                .id(SharedString::from(sc.id))
                                .w(sc_card_w)
                                .p(t.s(16.0))
                                .rounded(t.card_radius())
                                .bg(t.bg_elevated)
                                .border_1()
                                .border_color(t.border_hairline)
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(t.s(10.0))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                                .on_click(cx.listener(move |this, _, _, cx| match is_theme_action {
                                    Ok((theme, mt)) => {
                                        this.open_discover_theme_preset(theme, mt, cx);
                                    }
                                    Err((mt, cat, genre, min_imdb, yr, srt)) => {
                                        this.open_discover_preset(
                                            mt.to_string(),
                                            cat.to_string(),
                                            genre.to_string(),
                                            min_imdb,
                                            yr,
                                            srt,
                                            None,
                                            cx,
                                        );
                                    }
                                }))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .text_size(t.s(13.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.text_primary)
                                                .truncate()
                                                .child(sc.title),
                                        )
                                        .child(
                                            div()
                                                .text_size(t.s(11.5))
                                                .text_color(t.text_muted)
                                                .truncate()
                                                .child(sc.subtitle),
                                        ),
                                )
                                .child(icon_chevron(t.s(12.0), t.text_muted, true))
                        })),
                ),
        )
        // 3. Visual Popular Picks Grid (instant artwork browsing & Quick-Preview)
        .when(!app.home_bundle.trending_movies.is_empty(), |el| {
            el.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(t.s(12.0))
                    .child(
                        div()
                            .text_size(t.s(15.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_primary)
                            .child("Öne Çıkan Yapımlar"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .gap_x(t.s(16.0))
                            .gap_y(t.s(22.0))
                            .children(
                                app.home_bundle
                                    .trending_movies
                                    .iter()
                                    .take(trend_cols)
                                    .enumerate()
                                    .map(|(idx, item)| {
                                        render_cinema_poster_card_sized(
                                            &format!("search-zero-trend-{idx}-{}", item.id),
                                            item,
                                            None,
                                            None,
                                            card_w,
                                            poster_h,
                                            t,
                                            cx,
                                        )
                                    }),
                            ),
                    ),
            )
        })
        .into_any_element()
}

/// Extracts 1–2 crisp uppercase initials for circular person portrait fallbacks.
fn person_initials(name: &str) -> String {
    let parts: Vec<&str> = name.split_whitespace().collect();
    match parts.as_slice() {
        [] => "?".to_string(),
        [single] => single.chars().take(2).collect::<String>().to_uppercase(),
        [first, .., last] => {
            let mut out = String::new();
            if let Some(c) = first.chars().find(|c| c.is_alphanumeric()) {
                out.push(c);
            }
            if let Some(c) = last.chars().find(|c| c.is_alphanumeric()) {
                out.push(c);
            }
            if out.is_empty() {
                "?".to_string()
            } else {
                out.to_uppercase()
            }
        }
    }
}

/// Renders the `Kişiler` (People) horizontal strip of `248px x 58px` hairline chips
/// with `44x44` circular portrait (or crisp initials fallback) opening `open_person_drawer`.
fn render_search_people_strip(
    people: &[SearchPersonHit],
    max_items: usize,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let hover_bg = t.bg_surface_hover;
    let hover_border = t.border_strong;
    let fallback_bg = t.bg_surface;
    let fallback_fg = t.text_secondary;
    let initials_sz = t.s(13.5);

    div()
        .flex()
        .flex_col()
        .gap(t.s(10.0))
        .child(
            div()
                .flex()
                .flex_row()
                .items_baseline()
                .gap(t.s(8.0))
                .child(
                    div()
                        .text_size(t.s(15.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_primary)
                        .child("Kişiler"),
                )
                .child(
                    div()
                        .text_size(t.s(11.5))
                        .text_color(t.text_muted)
                        .child(people.len().to_string()),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(t.s(10.0))
                .children(people.iter().take(max_items).enumerate().map(|(idx, person)| {
                    let person_name = decode_html_entities(person.name.trim());
                    let display_name = person_name.clone();
                    let initials = person_initials(&person_name);
                    let loading_initials = initials.clone();
                    let fallback_initials = initials.clone();
                    let subline = person
                        .known_for
                        .as_deref()
                        .map(|s| decode_html_entities(s.trim()))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "Oyuncu · Filmografi".to_string());

                    let avatar: AnyElement = if let Some(ref url) = person.portrait {
                        img(url.clone())
                            .size_full()
                            .object_fit(ObjectFit::Cover)
                            .with_loading(move || {
                                div()
                                    .size_full()
                                    .bg(fallback_bg)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(initials_sz)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(fallback_fg)
                                    .child(loading_initials.clone())
                                    .into_any_element()
                            })
                            .with_fallback(move || {
                                div()
                                    .size_full()
                                    .bg(fallback_bg)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(initials_sz)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(fallback_fg)
                                    .child(fallback_initials.clone())
                                    .into_any_element()
                            })
                            .into_any_element()
                    } else {
                        div()
                            .size_full()
                            .bg(fallback_bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(initials_sz)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fallback_fg)
                            .child(initials)
                            .into_any_element()
                    };

                    div()
                        .id(SharedString::from(format!(
                            "search-person-{idx}-{}",
                            person.id
                        )))
                        .flex_shrink_0()
                        .w(t.s(248.0))
                        .h(t.s(58.0))
                        .px(t.s(8.0))
                        .rounded(px(12.0))
                        .bg(t.bg_elevated)
                        .border_1()
                        .border_color(t.border_hairline)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(10.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_person_drawer(person_name.clone(), cx);
                        }))
                        .child(
                            div()
                                .w(t.s(44.0))
                                .h(t.s(44.0))
                                .flex_shrink_0()
                                .rounded_full()
                                .overflow_hidden()
                                .bg(t.bg_surface)
                                .border_1()
                                .border_color(t.border_hairline)
                                .child(avatar),
                        )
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
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(t.text_primary)
                                        .truncate()
                                        .child(display_name),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(11.5))
                                        .text_color(t.text_muted)
                                        .truncate()
                                        .child(subline),
                                ),
                        )
                        .child(icon_chevron(t.s(11.0), t.text_muted, true))
                })),
        )
        .into_any_element()
}

/// Renders a poster card in Search results with optional tactile keyboard-selection highlight
/// (`t.border_focus` + `t.accent_soft` outline) while keeping exact `card_w` grid width.
#[allow(clippy::too_many_arguments)]
fn render_selectable_search_card(
    element_id: &str,
    item: &MetaSummary,
    progress_ratio: Option<f32>,
    is_selected: bool,
    card_w: Pixels,
    poster_h: Pixels,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    if !is_selected {
        return render_cinema_poster_card_sized(
            element_id,
            item,
            progress_ratio,
            None,
            card_w,
            poster_h,
            t,
            cx,
        );
    }

    let inner_w_f = (card_w.as_f32() - 8.0).max(120.0);
    let inner_h_f = (inner_w_f * 1.486).round();

    div()
        .flex_shrink_0()
        .w(card_w)
        .p(px(3.0))
        .rounded(px(t.radius_card + 4.0))
        .bg(t.accent_soft)
        .border_1()
        .border_color(t.border_focus)
        .shadow(t.card_shadow())
        .child(render_cinema_poster_card_sized(
            element_id,
            item,
            progress_ratio,
            None,
            px(inner_w_f),
            px(inner_h_f),
            t,
            cx,
        ))
        .into_any_element()
}

/// Live Concept-Aware Multi-Source Search Results:
/// Concept Header Bar + `Kişiler` Strip + Elevated Spotlight #1 + Library Strip + Keyboard-Navigable Grids.
fn render_search_live_results(
    app: &AetherApp,
    query: &str,
    filtered: &[MetaSummary],
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let people_limit = search_people_strip_limit(app.search_type_filter);
    let is_people_only = app.search_type_filter == SearchTypeFilter::People;

    if is_people_only {
        let max_people = people_limit.unwrap_or(16);
        return div()
            .flex()
            .flex_col()
            .gap(t.s(22.0))
            .child(if !app.search_people.is_empty() {
                render_search_people_strip(&app.search_people, max_people, t, cx)
            } else if app.search_loading || app.search_stage2_loading {
                render_skeleton_row_responsive(app.viewport_width_px, t)
            } else {
                div()
                    .py(t.s(56.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(t.s(8.0))
                    .child(
                        div()
                            .text_size(t.s(15.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_primary)
                            .child(format!("\"{query}\" için kişi bulunamadı")),
                    )
                    .child(
                        div()
                            .text_size(t.s(12.5))
                            .text_color(t.text_muted)
                            .child("Oyuncu, yönetmen veya senarist adı yazarak filmografileri keşfedebilirsiniz."),
                    )
                    .into_any_element()
            })
            .into_any_element();
    }

    let local_matches = app.search_local_matches();
    let spotlight = filtered.first();
    let movies = app.filtered_search_movies();
    let series = app.filtered_search_series();
    let (card_w, poster_h) = compute_responsive_poster_card_size(app.viewport_width_px, t);
    let text_primary = t.text_primary;
    let selected_item_key: Option<(&str, &str)> = app
        .search_selected_idx
        .and_then(|idx| filtered.get(idx))
        .map(|item| (item.id.as_str(), item.media_type.as_str()));
    let spotlight_selected = app.search_selected_idx == Some(0);
    let show_people = people_limit.is_some() && !app.search_people.is_empty();

    div()
        .flex()
        .flex_col()
        .gap(t.s(22.0))
        // Subtle Concept-Aware Editorial Header Bar (ONLY when query resolved a theme/concept)
        .when_some(app.search_concept_label.as_ref(), |el, label| {
            let label_owned = label.clone();
            let concept_theme = app.search_concept_theme;
            let active_mt = app
                .search_type_filter
                .as_media_type()
                .unwrap_or("all")
                .to_string();
            el.child(
                div()
                    .w_full()
                    .px(t.s(14.0))
                    .py(t.s(10.0))
                    .rounded(px(10.0))
                    .bg(rgba(0xffffff08))
                    .border_1()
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
                            .gap(t.s(8.0))
                            .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(t.accent))
                            .child(
                                div()
                                    .text_size(t.s(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_secondary)
                                    .child(format!("Konu araması: {label}")),
                            ),
                    )
                    .child(
                        div()
                            .id("search-concept-open-discover")
                            .flex_shrink_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(t.s(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_primary)
                            .cursor_pointer()
                            .hover(move |s| s.text_color(text_primary).opacity(0.85))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(theme) = concept_theme {
                                    this.open_discover_theme_preset(theme, &active_mt, cx);
                                } else {
                                    this.open_discover_custom_topic_preset(
                                        label_owned.clone(),
                                        &active_mt,
                                        cx,
                                    );
                                }
                            }))
                            .child("Keşfet'te Filtrele")
                            .child(icon_arrow_right(t.s(12.0), t.text_primary)),
                    ),
            )
        })
        // Kişiler (People) Strip from IMDb Suggestion nm* matches (All & People tabs only)
        .when(show_people, |el| {
            el.child(render_search_people_strip(
                &app.search_people,
                people_limit.unwrap_or(8),
                t,
                cx,
            ))
        })
        // Spotlight Top Match Hero Card (#1 match)
        .when_some(spotlight, |el, top| {
            el.child(render_spotlight_match_card(
                app,
                top,
                spotlight_selected,
                t,
                cx,
            ))
        })
        // Compact Kütüphanemde Bulunanlar strip (smooth mouse-scrollable rail)
        .when(!local_matches.is_empty(), |el| {
            let hover_bg = t.bg_surface_hover;
            let fallback_bg = t.bg_surface;
            let local_cards: Vec<AnyElement> = local_matches
                .iter()
                .enumerate()
                .map(|(idx, entry)| {
                    let id = entry.id.clone();
                    let mt = entry.media_type.clone();
                    let poster_url = entry
                        .poster
                        .clone()
                        .or_else(|| metahub_poster_url(&entry.id));
                    let mut meta_parts = Vec::new();
                    if let Some(ref y) = entry.year {
                        meta_parts.push(y.chars().take(4).collect::<String>());
                    }
                    if let Some(st) = entry.status {
                        meta_parts.push(st.label_tr().to_string());
                    }
                    if let Some(ref imdb) = entry.imdb_rating {
                        meta_parts.push(format!("IMDb {imdb}"));
                    }
                    let sub_lbl = if meta_parts.is_empty() {
                        if entry.media_type == "series" {
                            "Dizi".to_string()
                        } else {
                            "Film".to_string()
                        }
                    } else {
                        meta_parts.join(" · ")
                    };

                    div()
                        .id(SharedString::from(format!("search-local-{idx}-{}", entry.id)))
                        .flex_shrink_0()
                        .w(t.s(252.0))
                        .h(t.s(68.0))
                        .p(t.s(7.0))
                        .rounded(px(10.0))
                        .bg(t.bg_elevated)
                        .border_1()
                        .border_color(t.border_hairline)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(11.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.should_suppress_rail_click() {
                                return;
                            }
                            this.close_hover_stage(cx);
                            this.open_detail(mt.clone(), id.clone(), cx);
                        }))
                        .child(
                            div()
                                .w(t.s(38.0))
                                .h(t.s(54.0))
                                .flex_shrink_0()
                                .rounded(px(5.0))
                                .bg(t.bg_surface)
                                .overflow_hidden()
                                .when_some(poster_url, |pel, url| {
                                    pel.child(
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
                                    )
                                }),
                        )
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
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_primary)
                                        .truncate()
                                        .child(entry.title.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(11.0))
                                        .text_color(t.text_muted)
                                        .truncate()
                                        .child(sub_lbl),
                                ),
                        )
                        .into_any_element()
                })
                .collect();

            el.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(t.s(10.0))
                    .child(
                        div()
                            .text_size(t.s(14.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_primary)
                            .child("Kütüphanemde"),
                    )
                    .child(render_horizontal_scroll_rail(
                        "search-local-strip",
                        local_matches.len(),
                        4,
                        t.s(12.0),
                        t.s(16.0),
                        local_cards,
                        app,
                        t,
                        cx,
                    )),
            )
        })
        // Loading Skeleton OR Empty State OR Clean Movies & Series Grids
        .child(
            if (app.search_loading || app.search_stage2_loading)
                && filtered.is_empty()
                && !show_people
            {
                render_skeleton_row_responsive(app.viewport_width_px, t)
            } else if filtered.is_empty() && local_matches.is_empty() && !show_people {
                div()
                    .py(t.s(56.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(t.s(8.0))
                    .child(
                        div()
                            .text_size(t.s(15.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_primary)
                            .child(format!("\"{query}\" için sonuç bulunamadı")),
                    )
                    .child(
                        div()
                            .text_size(t.s(12.5))
                            .text_color(t.text_muted)
                            .child("Farklı bir başlık, oyuncu, konu (örn. post-apokaliptik) veya IMDb kodu (tt15239678) girebilirsiniz."),
                    )
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .flex_col()
                    .gap(t.s(28.0))
                    .when(!movies.is_empty(), |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(t.s(14.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_baseline()
                                        .gap(t.s(10.0))
                                        .child(
                                            div()
                                                .text_size(t.s(17.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.text_primary)
                                                .child("Filmler"),
                                        )
                                        .child(
                                            div()
                                                .text_size(t.s(11.5))
                                                .text_color(t.text_muted)
                                                .child(format!("{}", movies.len())),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .flex_wrap()
                                        .gap_x(t.s(16.0))
                                        .gap_y(t.s(24.0))
                                        .children(movies.iter().enumerate().map(|(idx, item)| {
                                            let prog = app
                                                .library
                                                .get(&item.id)
                                                .map(|e| e.progress_ratio())
                                                .filter(|&r| r > 0.02 && r < 0.96);
                                            let is_selected = selected_item_key
                                                == Some((item.id.as_str(), item.media_type.as_str()));
                                            render_selectable_search_card(
                                                &format!("search-mov-{idx}-{}", item.id),
                                                item,
                                                prog,
                                                is_selected,
                                                card_w,
                                                poster_h,
                                                t,
                                                cx,
                                            )
                                        })),
                                ),
                        )
                    })
                    .when(!series.is_empty(), |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(t.s(14.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_baseline()
                                        .gap(t.s(10.0))
                                        .child(
                                            div()
                                                .text_size(t.s(17.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.text_primary)
                                                .child("Diziler"),
                                        )
                                        .child(
                                            div()
                                                .text_size(t.s(11.5))
                                                .text_color(t.text_muted)
                                                .child(format!("{}", series.len())),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .flex_wrap()
                                        .gap_x(t.s(16.0))
                                        .gap_y(t.s(24.0))
                                        .children(series.iter().enumerate().map(|(idx, item)| {
                                            let prog = app
                                                .library
                                                .get(&item.id)
                                                .map(|e| e.progress_ratio())
                                                .filter(|&r| r > 0.02 && r < 0.96);
                                            let is_selected = selected_item_key
                                                == Some((item.id.as_str(), item.media_type.as_str()));
                                            render_selectable_search_card(
                                                &format!("search-ser-{idx}-{}", item.id),
                                                item,
                                                prog,
                                                is_selected,
                                                card_w,
                                                poster_h,
                                                t,
                                                cx,
                                            )
                                        })),
                                ),
                        )
                    })
                    .into_any_element()
            },
        )
        .into_any_element()
}

/// Hydrates sparse search-result metadata (`imdb_rating`, `genres`, `description`, `runtime`, `background`)
/// from already-loaded catalogs or user library so Spotlight #1 never displays boilerplate filler copy.
fn hydrate_spotlight_meta(app: &AetherApp, raw: &MetaSummary) -> MetaSummary {
    let mut item = raw.clone();

    // 1. Check rich hero_slides MetaDetail first
    if let Some(d) = app.home_bundle.hero_slides.iter().find(|h| h.id == item.id) {
        if item.imdb_rating.as_deref().map(str::trim).unwrap_or("").is_empty() {
            item.imdb_rating = d.imdb_rating.clone();
        }
        if item.genres.is_empty() {
            item.genres = d.genres.clone();
        }
        if item.description.as_deref().map(str::trim).unwrap_or("").is_empty() {
            item.description = d.description.clone();
        }
        if item.runtime.as_deref().map(str::trim).unwrap_or("").is_empty() {
            item.runtime = d.runtime.clone();
        }
        if item.background.is_none() {
            item.background = d.background.clone();
        }
        if item.release_info.as_deref().map(str::trim).unwrap_or("").is_empty() {
            item.release_info = d.release_info.clone().or_else(|| d.year.clone());
        }
    }

    // 2. Check home_bundle & discover_items summaries
    let catalog_iter = app
        .home_bundle
        .trending_movies
        .iter()
        .chain(app.home_bundle.popular_series.iter())
        .chain(app.home_bundle.top_rated_movies.iter())
        .chain(app.home_bundle.top_rated_series.iter())
        .chain(app.home_bundle.new_releases_movies.iter())
        .chain(app.home_bundle.new_releases_series.iter())
        .chain(app.home_bundle.scifi_thriller.iter())
        .chain(app.home_bundle.action_adventure.iter())
        .chain(app.home_bundle.crime_drama.iter())
        .chain(app.home_bundle.animation_picks.iter())
        .chain(app.discover_items.iter());

    if let Some(m) = catalog_iter.into_iter().find(|m| m.id == item.id) {
        if item.imdb_rating.as_deref().map(str::trim).unwrap_or("").is_empty() {
            item.imdb_rating = m.imdb_rating.clone();
        }
        if item.genres.is_empty() {
            item.genres = m.genres.clone();
        }
        if item.description.as_deref().map(str::trim).unwrap_or("").is_empty() {
            item.description = m.description.clone();
        }
        if item.runtime.as_deref().map(str::trim).unwrap_or("").is_empty() {
            item.runtime = m.runtime.clone();
        }
        if item.background.is_none() {
            item.background = m.background.clone();
        }
        if item.release_info.as_deref().map(str::trim).unwrap_or("").is_empty() {
            item.release_info = m.release_info.clone();
        }
    }

    // 3. Check user library entry
    if let Some(lib) = app.library.get(&item.id) {
        if item.imdb_rating.as_deref().map(str::trim).unwrap_or("").is_empty() {
            item.imdb_rating = lib.imdb_rating.clone();
        }
        if item.background.is_none() {
            item.background = lib.background.clone();
        }
        if item.release_info.as_deref().map(str::trim).unwrap_or("").is_empty() {
            item.release_info = lib.year.clone();
        }
    }

    item
}

/// Elevated Spotlight #1 Match Card with 3-layer OLED cinema vignette (matching `detail.rs`),
/// Metahub ClearLogo transparent PNG (`h(44px)` with `24px` bold title fallback), hydrated metadata,
/// Turkish synopsis, and Detail-first `Sayfaya Git`, `Fragman`, `Önizle`, and circular `+` controls.
fn render_spotlight_match_card(
    app: &AetherApp,
    raw_item: &MetaSummary,
    is_selected: bool,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let item = hydrate_spotlight_meta(app, raw_item);
    let bg_url = item
        .background
        .clone()
        .or_else(|| metahub_background_url(&item.id))
        .or_else(|| item.poster.clone());
    let poster_url = item
        .poster
        .clone()
        .or_else(|| metahub_poster_url(&item.id));
    let logo_url = crate::api::metahub_logo_url(&item.id);
    let decoded_title = decode_html_entities(item.name.trim());

    let mut facts = vec![if item.media_type == "series" {
        "Dizi".to_string()
    } else {
        "Film".to_string()
    }];
    if let Some(ref y) = item.release_info {
        if !y.trim().is_empty() {
            facts.push(y.trim().to_string());
        }
    }
    if let Some(ref rt) = item.runtime {
        let formatted = format_runtime_tr(rt);
        if !formatted.is_empty() {
            facts.push(formatted);
        }
    }
    if let Some(ref imdb) = item.imdb_rating {
        if !imdb.trim().is_empty() {
            facts.push(format!("IMDb {}", imdb.trim()));
        }
    }
    for g in item.genres.iter().take(2) {
        facts.push(localize_genre_tr(g).to_string());
    }
    let facts_line = facts.join(" · ");
    let synopsis = item
        .description
        .as_deref()
        .map(sanitize_synopsis_source)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_words(&app.display_text_tr(&s), 210));

    let detail_mt = item.media_type.clone();
    let detail_id = item.id.clone();
    let tr_mt = item.media_type.clone();
    let tr_id = item.id.clone();
    let tr_title = decoded_title.clone();
    let prev_mt = item.media_type.clone();
    let prev_id = item.id.clone();
    let list_item = item.clone();
    let in_lib = app.is_in_library(&item.id);

    let fallback_bg = t.bg_surface;
    let cta_hover = t.cta_bg_hover;
    let glass_hover = t.bg_surface_hover;
    let bg_elev = t.bg_elevated;
    let text_primary = t.text_primary;
    let title_sz = t.s(24.0);
    let title_lh = t.s(28.0);

    let logo_or_title: AnyElement = if let Some(url) = logo_url {
        let loading_title = decoded_title.clone();
        let fallback_title = decoded_title.clone();
        img(url)
            .h(t.s(44.0))
            .max_w(t.s(300.0))
            .object_fit(ObjectFit::Contain)
            .with_loading(move || {
                div()
                    .text_size(title_sz)
                    .line_height(title_lh)
                    .font_weight(FontWeight::BOLD)
                    .text_color(text_primary)
                    .truncate()
                    .child(loading_title.clone())
                    .into_any_element()
            })
            .with_fallback(move || {
                div()
                    .text_size(title_sz)
                    .line_height(title_lh)
                    .font_weight(FontWeight::BOLD)
                    .text_color(text_primary)
                    .truncate()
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
            .truncate()
            .child(decoded_title)
            .into_any_element()
    };

    div()
        .relative()
        .w_full()
        .min_h(t.s(204.0))
        .rounded(t.panel_radius())
        .bg(t.bg_elevated)
        .border_1()
        .border_color(if is_selected {
            t.border_focus
        } else {
            t.border_hairline
        })
        .overflow_hidden()
        .shadow(t.card_shadow())
        // Full-bleed widescreen backdrop artwork so top-right breathes brightly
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
        // 3-Layer OLED Cinema Vignette (matching detail.rs: luminous top-right, 100% legible bottom-left)
        // Layer 1a + 1b: Smooth multi-stop bottom upward scrim
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(gpui::relative(0.72))
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(bg_elev.alpha(0.0), 0.0),
                    linear_color_stop(bg_elev.alpha(0.84), 0.74),
                )),
        )
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(gpui::relative(0.36))
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(bg_elev.alpha(0.0), 0.0),
                    linear_color_stop(bg_elev.alpha(0.96), 0.99),
                )),
        )
        // Layer 2: Left horizontal readability scrim
        .child(
            div().absolute().inset_0().bg(linear_gradient(
                90.0,
                linear_color_stop(bg_elev.alpha(0.92), 0.0),
                linear_color_stop(bg_elev.alpha(0.0), 0.64),
            )),
        )
        // Layer 3: Subtle top edge fade
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(t.s(44.0))
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(bg_elev.alpha(0.42), 0.0),
                    linear_color_stop(bg_elev.alpha(0.0), 1.0),
                )),
        )
        // Subtle left accent rail when highlighted by keyboard navigation
        .when(is_selected, |el| {
            el.child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(3.0))
                    .bg(t.accent),
            )
        })
        .child(
            div()
                .relative()
                .w_full()
                .min_h(t.s(204.0))
                .p(t.s(20.0))
                .flex()
                .flex_row()
                .items_end()
                .gap(t.s(18.0))
                .child(
                    div()
                        .w(t.s(102.0))
                        .h(t.s(152.0))
                        .flex_shrink_0()
                        .rounded(t.card_radius())
                        .bg(t.bg_surface)
                        .border_1()
                        .border_color(t.border_hairline)
                        .overflow_hidden()
                        .shadow(t.card_shadow())
                        .when_some(poster_url, |el, url| {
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
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(t.s(7.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(8.0))
                                .child(
                                    div()
                                        .text_size(t.s(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_muted)
                                        .child("EN İYİ EŞLEŞME"),
                                )
                                .when(is_selected, |sel| {
                                    sel.child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(1.5))
                                            .rounded(px(5.0))
                                            .bg(t.accent_soft)
                                            .border_1()
                                            .border_color(t.border_focus)
                                            .text_size(t.s(10.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.text_primary)
                                            .child("Enter"),
                                    )
                                }),
                        )
                        .child(logo_or_title)
                        .child(
                            div()
                                .text_size(t.s(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_secondary)
                                .child(facts_line),
                        )
                        .when_some(synopsis, |el, plot| {
                            el.child(
                                div()
                                    .max_w(t.s(680.0))
                                    .text_size(t.s(12.5))
                                    .line_height(t.s(18.0))
                                    .text_color(t.text_secondary)
                                    .line_clamp(2)
                                    .child(plot),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(8.0))
                                .pt(px(4.0))
                                // Pure-white Detail-first Sayfaya Git (NEVER auto-plays blindly!)
                                .child(
                                    div()
                                        .id("search-spot-detail")
                                        .h(t.s(36.0))
                                        .px(t.s(18.0))
                                        .rounded(t.pill_radius())
                                        .bg(t.cta_bg)
                                        .text_color(t.cta_text)
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(t.s(7.0))
                                        .text_size(t.s(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(cta_hover))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_detail(
                                                detail_mt.clone(),
                                                detail_id.clone(),
                                                cx,
                                            );
                                        }))
                                        .child("Sayfaya Git")
                                        .child(icon_arrow_right(t.s(12.0), t.cta_text)),
                                )
                                // Frosted Fragman
                                .child(
                                    div()
                                        .id("search-spot-trailer")
                                        .h(t.s(36.0))
                                        .px(t.s(15.0))
                                        .rounded(t.pill_radius())
                                        .bg(t.bg_glass)
                                        .border_1()
                                        .border_color(t.border_strong)
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(t.s(6.0))
                                        .text_size(t.s(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_primary)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(glass_hover))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.play_trailer_by_id(
                                                tr_mt.clone(),
                                                tr_id.clone(),
                                                tr_title.clone(),
                                                None,
                                                Some(window),
                                                cx,
                                            );
                                        }))
                                        .child(icon_film_reel(t.s(13.0), t.text_primary))
                                        .child(if app.trailer_loading {
                                            "Yükleniyor..."
                                        } else {
                                            "Fragman"
                                        }),
                                )
                                // Frosted Önizle
                                .child(
                                    div()
                                        .id("search-spot-preview")
                                        .h(t.s(36.0))
                                        .px(t.s(15.0))
                                        .rounded(t.pill_radius())
                                        .bg(t.bg_glass)
                                        .border_1()
                                        .border_color(t.border_subtle)
                                        .flex()
                                        .items_center()
                                        .text_size(t.s(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_primary)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(glass_hover))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_quick_preview(
                                                prev_mt.clone(),
                                                prev_id.clone(),
                                                cx,
                                            );
                                        }))
                                        .child("Önizle"),
                                )
                                // Circular Watchlist toggle
                                .child(
                                    div()
                                        .id("search-spot-library")
                                        .w(t.s(36.0))
                                        .h(t.s(36.0))
                                        .rounded_full()
                                        .bg(if in_lib { t.bg_surface } else { t.bg_glass })
                                        .border_1()
                                        .border_color(t.border_subtle)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(glass_hover))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.toggle_summary_in_library(&list_item, cx);
                                        }))
                                        .child(if in_lib {
                                            icon_check(t.s(13.0), t.status_ok)
                                        } else {
                                            icon_plus(t.s(13.0), t.text_primary)
                                        }),
                                ),
                        ),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{person_initials, search_people_strip_limit};
    use crate::app::SearchTypeFilter;

    #[test]
    fn search_people_strip_gates_to_all_and_people_tabs() {
        assert_eq!(search_people_strip_limit(SearchTypeFilter::All), Some(8));
        assert_eq!(search_people_strip_limit(SearchTypeFilter::People), Some(16));
        assert_eq!(search_people_strip_limit(SearchTypeFilter::Movies), None);
        assert_eq!(search_people_strip_limit(SearchTypeFilter::Series), None);
    }

    #[test]
    fn person_initials_handles_single_multi_and_empty_names() {
        assert_eq!(person_initials("Denis Villeneuve"), "DV");
        assert_eq!(person_initials("Zendaya"), "ZE");
        assert_eq!(person_initials("   "), "?");
    }
}
