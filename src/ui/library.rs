use gpui::{
    div, prelude::*, px, rgba, AnyElement, Context, FontWeight, MouseButton, ScrollEvent,
    SharedString,
};

use crate::api::stremio::{parse_meta_imdb, MetaSummary};
use crate::app::{ActiveInput, AetherApp, OpenDropdown, Route};
use crate::core::library::{LibraryEntry, LibraryFilterTab, LibrarySort, WatchStatus};
use crate::ui::theme::ThemeTokens;
use crate::ui::{
    compute_responsive_poster_card_size, format_relative_time_tr, icon_close, icon_plus,
    icon_search_glass, render_active_filter_chip, render_cinema_poster_card_sized,
    render_dropdown_trigger, render_popover_item, render_popover_menu, render_text_tab,
};

/// Clean 7-tab Library navigation bar (borderless text tabs — ZERO pill soup!).
const LIBRARY_TOOLBAR_TABS: &[(&str, LibraryFilterTab)] = &[
    ("Tümü", LibraryFilterTab::All),
    ("Stremio", LibraryFilterTab::StremioLibrary),
    ("Devam Et", LibraryFilterTab::ContinueWatching),
    ("İzliyorum", LibraryFilterTab::Watching),
    ("İzledim", LibraryFilterTab::Completed),
    ("İzleyeceğim", LibraryFilterTab::Planned),
    ("Favoriler", LibraryFilterTab::Favorites),
];

fn entry_to_summary(entry: &LibraryEntry) -> MetaSummary {
    MetaSummary {
        id: entry.id.clone(),
        media_type: entry.media_type.clone(),
        name: entry.title.clone(),
        poster: entry.poster.clone(),
        background: entry.background.clone(),
        logo: None,
        description: None,
        release_info: entry.year.clone(),
        imdb_rating: entry.imdb_rating.clone(),
        genres: Vec::new(),
        runtime: None,
    }
}

fn entry_editorial_subtitle(entry: &LibraryEntry) -> String {
    let progress = entry.progress_ratio();
    if let Some(ref ep) = entry.last_episode {
        if progress > 0.02 && progress < 0.96 {
            return format!("{ep} · %{:.0}", progress * 100.0);
        }
        return ep.clone();
    }

    let mut parts: Vec<String> = Vec::new();
    if let Some(ref y) = entry.year {
        let short_y: String = y.chars().take(4).collect();
        if short_y.len() == 4 && short_y.chars().all(|c| c.is_ascii_digit()) {
            parts.push(short_y);
        }
    }
    if let Some(rating) = entry
        .imdb_rating
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && parse_meta_imdb(Some(s)).is_some())
    {
        parts.push(format!("IMDb {rating}"));
    } else if let Some(st) = entry.status {
        parts.push(st.label_tr().to_string());
    }
    if let Some(r) = entry.rating {
        parts.push(format!("{r}/10"));
    }

    if parts.is_empty() {
        if entry.media_type.eq_ignore_ascii_case("series") {
            "Dizi".to_string()
        } else {
            "Film".to_string()
        }
    } else {
        parts.join(" · ")
    }
}

/// Anti-AI-Slop `Kütüphane` (Library) experience (Apple TV+ x Linear x Zed):
/// - Guest Mode: slim 52px single-row Stremio Connect hairline bar (`Tarayıcı ile Bağlan` +
///   `E-posta ile Giriş` modal popover) instead of the bulky 160px boxed card
/// - Authenticated: quiet compact account header status + `Eşitle` action
/// - ONE single sticky 48px minimalist toolbar (7 borderless text tabs on left; 3 quiet 34px
///   dropdowns `Tip`, `Koleksiyon` [with `+ Yeni Liste` inside!], `Sırala` on right — search input lives
///   in the spacious top header bar so 3-digit tab counts NEVER collide with dropdowns!)
/// - >= 85% pure spacious artwork using `render_cinema_poster_card` (click -> Movie/Series Detail!)
/// - O(1) memoized counts & filtered slice + paginated 60-card chunks for 120fps on 839+ items!
pub fn render_library(app: &AetherApp, t: &ThemeTokens, cx: &mut Context<AetherApp>) -> AnyElement {
    let counts = app.library_counts();
    let entries = app.filtered_library_entries();
    let total_entries = entries.len();
    let visible_count = app.library_visible_limit.max(60).min(total_entries);
    let visible_entries = &entries[..visible_count];
    let has_more_entries = visible_count < total_entries;
    let is_auth = app.session.is_authenticated();
    let new_col_focused = app.active_input == ActiveInput::NewCollection;

    let type_open = app.open_dropdown == OpenDropdown::LibraryType;
    let col_open = app.open_dropdown == OpenDropdown::LibraryCollection;
    let sort_open = app.open_dropdown == OpenDropdown::LibrarySort;

    let type_label = match app.library_filter.media_type.as_deref() {
        Some("movie") => "Filmler",
        Some("series") => "Diziler",
        _ => "Tümü",
    };
    let type_non_default = app.library_filter.media_type.is_some();

    let active_col_name: Option<String> = app
        .library_filter
        .collection_id
        .as_deref()
        .and_then(|cid| {
            app.library
                .collections
                .iter()
                .find(|c| c.id == cid)
                .map(|c| c.name.clone())
        });
    let col_label = active_col_name
        .clone()
        .unwrap_or_else(|| "Tümü".to_string());
    let col_non_default = app.library_filter.collection_id.is_some();

    let sort_label = app.library_filter.sort.label_tr();
    let sort_non_default = app.library_filter.sort != LibrarySort::LastWatchedDesc;

    let has_active_chips =
        type_non_default || col_non_default || !app.library_filter.query.trim().is_empty();

    let hover_control = t.bg_control_hover;
    let hover_surface = t.bg_surface_hover;
    let cta_hover = t.cta_bg_hover;
    let text_primary = t.text_primary;
    let show_stats_btn = counts.all > 0;
    let stats_modal_open = app.open_dropdown == OpenDropdown::LibraryStatsModal;

    div()
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        // 1. Slim 52px Single-Row Stremio Connect Bar (Guest) OR Quiet Header Account Strip (Logged In)
        .child(if !is_auth {
            render_slim_guest_connect_bar(app, show_stats_btn, t, cx)
        } else {
            render_authenticated_account_bar(app, counts.stremio_library, show_stats_btn, t, cx)
        })
        // 2. ONE Single Clean 48px Sticky Toolbar (OUTSIDE smooth-scroll viewport so popovers NEVER clip!)
        .child(
            div()
                .flex_shrink_0()
                .w_full()
                .h(t.s(48.0))
                .px(t.s(28.0))
                .border_b_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(t.s(12.0))
                // Left: 7 Borderless Text Tabs with subtle active underline & muted counts
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(8.0))
                        .min_w_0()
                        .children(LIBRARY_TOOLBAR_TABS.iter().map(|&(label, tab)| {
                            let active = app.library_filter.tab == tab;
                            let cnt = counts.count_for_tab(tab);
                            render_text_tab(
                                format!("lib-tab-{}", tab.label_en()),
                                label,
                                (cnt > 0).then_some(cnt),
                                active,
                                t,
                                move |this, _, _, cx| {
                                    this.library_filter.tab = tab;
                                    this.close_dropdown(cx);
                                    cx.notify();
                                },
                                cx,
                            )
                        })),
                )
                // Right: 3 Quiet Dropdowns (Tip, Koleksiyon, Sırala) with clean breathing room
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(7.0))
                        .flex_shrink_0()
                        // Dropdown 1: Tip
                        .child(
                            div()
                                .relative()
                                .child(render_dropdown_trigger(
                                    "lib-dd-type",
                                    Some("Tip:"),
                                    type_label,
                                    None,
                                    type_open,
                                    type_non_default,
                                    t,
                                    |this, _, _, cx| {
                                        this.toggle_dropdown(OpenDropdown::LibraryType, cx);
                                    },
                                    cx,
                                ))
                                .when(type_open, |el| {
                                    el.child(render_popover_menu(
                                        "lib-popover-type",
                                        t.s(192.0),
                                        true,
                                        t,
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.0))
                                            .children(
                                                [
                                                    (format!("Tümü ({})", counts.all), None),
                                                    (
                                                        format!("Filmler ({})", counts.movies),
                                                        Some("movie"),
                                                    ),
                                                    (
                                                        format!("Diziler ({})", counts.series),
                                                        Some("series"),
                                                    ),
                                                ]
                                                .into_iter()
                                                .enumerate()
                                                .map(|(i, (lbl, mt))| {
                                                    let selected =
                                                        app.library_filter.media_type.as_deref()
                                                            == mt;
                                                    let mt_owned = mt.map(str::to_string);
                                                    render_popover_item(
                                                        format!("lib-type-opt-{i}"),
                                                        lbl,
                                                        selected,
                                                        t,
                                                        move |this, _, _, cx| {
                                                            this.library_filter.media_type =
                                                                mt_owned.clone();
                                                            this.close_dropdown(cx);
                                                            cx.notify();
                                                        },
                                                        cx,
                                                    )
                                                }),
                                            )
                                            .into_any_element(),
                                        cx,
                                    ))
                                }),
                        )
                        // Dropdown 2: Koleksiyon (includes `+ Yeni Liste` inside popover!)
                        .child(
                            div()
                                .relative()
                                .child(render_dropdown_trigger(
                                    "lib-dd-collection",
                                    Some("Koleksiyon:"),
                                    col_label,
                                    None,
                                    col_open,
                                    col_non_default,
                                    t,
                                    |this, _, _, cx| {
                                        this.toggle_dropdown(OpenDropdown::LibraryCollection, cx);
                                    },
                                    cx,
                                ))
                                .when(col_open, |el| {
                                    let all_sel = app.library_filter.collection_id.is_none();
                                    el.child(render_popover_menu(
                                        "lib-popover-collection",
                                        t.s(252.0),
                                        true,
                                        t,
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.0))
                                            .child(render_popover_item(
                                                "lib-col-opt-all",
                                                "Tüm Listeler",
                                                all_sel,
                                                t,
                                                |this, _, _, cx| {
                                                    this.library_filter.collection_id = None;
                                                    this.close_dropdown(cx);
                                                    cx.notify();
                                                },
                                                cx,
                                            ))
                                            .children(app.library.collections.iter().map(|col| {
                                                let selected = app
                                                    .library_filter
                                                    .collection_id
                                                    .as_deref()
                                                    == Some(col.id.as_str());
                                                let col_id = col.id.clone();
                                                let del_id = col.id.clone();
                                                let col_name = col.name.clone();
                                                let is_default = col.id == "col-weekend"
                                                    || col.id == "col-classics";
                                                div()
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(2.0))
                                                    .child(
                                                        div().flex_1().min_w_0().child(
                                                            render_popover_item(
                                                                format!("lib-col-opt-{}", col.id),
                                                                col_name,
                                                                selected,
                                                                t,
                                                                move |this, _, _, cx| {
                                                                    this.library_filter
                                                                        .collection_id =
                                                                        if selected {
                                                                            None
                                                                        } else {
                                                                            Some(col_id.clone())
                                                                        };
                                                                    this.close_dropdown(cx);
                                                                    cx.notify();
                                                                },
                                                                cx,
                                                            ),
                                                        ),
                                                    )
                                                    .when(!is_default, |row| {
                                                        row.child(
                                                            div()
                                                                .id(SharedString::from(format!(
                                                                    "lib-col-del-{}",
                                                                    col.id
                                                                )))
                                                                .w(t.s(26.0))
                                                                .h(t.s(26.0))
                                                                .rounded(px(6.0))
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .cursor_pointer()
                                                                .hover(move |s| {
                                                                    s.bg(hover_surface)
                                                                })
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.delete_library_collection(
                                                                            del_id.clone(),
                                                                            cx,
                                                                        );
                                                                    },
                                                                ))
                                                                .child(icon_close(
                                                                    t.s(10.0),
                                                                    t.text_muted,
                                                                )),
                                                        )
                                                    })
                                            }))
                                            // Hairline separator + `+ Yeni Liste` inside popover
                                            .child(
                                                div()
                                                    .mt(px(4.0))
                                                    .pt(px(6.0))
                                                    .border_t_1()
                                                    .border_color(t.border_hairline)
                                                    .child(if app.creating_collection {
                                                        div()
                                                            .flex()
                                                            .flex_row()
                                                            .items_center()
                                                            .gap(px(6.0))
                                                            .px(px(4.0))
                                                            .child(
                                                                div()
                                                                    .id("lib-new-col-input")
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .h(t.s(30.0))
                                                                    .px(t.s(9.0))
                                                                    .rounded(px(7.0))
                                                                    .bg(t.bg_base)
                                                                    .border_1()
                                                                    .border_color(
                                                                        if new_col_focused {
                                                                            t.border_focus
                                                                        } else {
                                                                            t.border_subtle
                                                                        },
                                                                    )
                                                                    .flex()
                                                                    .items_center()
                                                                    .cursor_pointer()
                                                                    .on_click(cx.listener(
                                                                        |this, _, window, cx| {
                                                                            this.focus_input(
                                                                                ActiveInput::NewCollection,
                                                                                window,
                                                                                cx,
                                                                            );
                                                                        },
                                                                    ))
                                                                    .child(
                                                                        div()
                                                                            .text_size(t.s(11.5))
                                                                            .text_color(
                                                                                if app
                                                                                    .new_collection_input
                                                                                    .is_empty()
                                                                                {
                                                                                    t.text_muted
                                                                                } else {
                                                                                    t.text_primary
                                                                                },
                                                                            )
                                                                            .truncate()
                                                                            .child(
                                                                                if app
                                                                                    .new_collection_input
                                                                                    .is_empty()
                                                                                {
                                                                                    "Liste adı..."
                                                                                        .to_string()
                                                                                } else if new_col_focused
                                                                                {
                                                                                    format!(
                                                                                        "{}|",
                                                                                        app.new_collection_input
                                                                                    )
                                                                                } else {
                                                                                    app.new_collection_input
                                                                                        .clone()
                                                                                },
                                                                            ),
                                                                    ),
                                                            )
                                                            .child(
                                                                div()
                                                                    .id("lib-new-col-save")
                                                                    .h(t.s(30.0))
                                                                    .px(t.s(10.0))
                                                                    .rounded(px(7.0))
                                                                    .bg(t.cta_bg)
                                                                    .text_color(t.cta_text)
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_center()
                                                                    .text_size(t.s(11.5))
                                                                    .font_weight(
                                                                        FontWeight::SEMIBOLD,
                                                                    )
                                                                    .cursor_pointer()
                                                                    .hover(move |s| {
                                                                        s.bg(cta_hover)
                                                                    })
                                                                    .on_click(cx.listener(
                                                                        |this, _, _, cx| {
                                                                            this.create_library_collection(
                                                                                cx,
                                                                            );
                                                                            this.close_dropdown(cx);
                                                                        },
                                                                    ))
                                                                    .child("Ekle"),
                                                            )
                                                            .into_any_element()
                                                    } else {
                                                        div()
                                                            .id("lib-new-col-trigger")
                                                            .w_full()
                                                            .h(t.s(32.0))
                                                            .px(t.s(10.0))
                                                            .rounded(px(7.0))
                                                            .flex()
                                                            .flex_row()
                                                            .items_center()
                                                            .gap(px(7.0))
                                                            .text_size(t.s(12.5))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(t.text_primary)
                                                            .cursor_pointer()
                                                            .hover(move |s| s.bg(hover_surface))
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.creating_collection = true;
                                                                    this.focus_input(
                                                                        ActiveInput::NewCollection,
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child(icon_plus(
                                                                t.s(12.0),
                                                                t.text_primary,
                                                            ))
                                                            .child("Yeni Liste")
                                                            .into_any_element()
                                                    }),
                                            )
                                            .into_any_element(),
                                        cx,
                                    ))
                                }),
                        )
                        // Dropdown 3: Sırala
                        .child(
                            div()
                                .relative()
                                .child(render_dropdown_trigger(
                                    "lib-dd-sort",
                                    Some("Sırala:"),
                                    sort_label,
                                    None,
                                    sort_open,
                                    sort_non_default,
                                    t,
                                    |this, _, _, cx| {
                                        this.toggle_dropdown(OpenDropdown::LibrarySort, cx);
                                    },
                                    cx,
                                ))
                                .when(sort_open, |el| {
                                    el.child(render_popover_menu(
                                        "lib-popover-sort",
                                        t.s(196.0),
                                        true,
                                        t,
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.0))
                                            .children(LibrarySort::ALL.iter().map(|&srt| {
                                                let selected = app.library_filter.sort == srt;
                                                render_popover_item(
                                                    format!("lib-sort-opt-{srt:?}"),
                                                    srt.label_tr(),
                                                    selected,
                                                    t,
                                                    move |this, _, _, cx| {
                                                        this.library_filter.sort = srt;
                                                        this.close_dropdown(cx);
                                                        cx.notify();
                                                    },
                                                    cx,
                                                )
                                            }))
                                            .into_any_element(),
                                        cx,
                                    ))
                                }),
                        ),
                ),
        )
        // 3. Conditional Active Filter Chips Strip (0px at default rest!)
        .when(has_active_chips, |el| {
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
                    .gap(t.s(7.0))
                    .when(type_non_default, |row| {
                        row.child(render_active_filter_chip(
                            "lib-chip-type",
                            format!("Tip: {type_label}"),
                            t,
                            |this, _, _, cx| {
                                this.library_filter.media_type = None;
                                cx.notify();
                            },
                            cx,
                        ))
                    })
                    .when_some(active_col_name, |row, cname| {
                        row.child(render_active_filter_chip(
                            "lib-chip-col",
                            format!("Koleksiyon: {cname}"),
                            t,
                            |this, _, _, cx| {
                                this.library_filter.collection_id = None;
                                cx.notify();
                            },
                            cx,
                        ))
                    })
                    .when(!app.library_filter.query.trim().is_empty(), |row| {
                        row.child(render_active_filter_chip(
                            "lib-chip-query",
                            format!("\"{}\"", app.library_filter.query.trim()),
                            t,
                            |this, _, _, cx| {
                                this.library_filter.query.clear();
                                cx.notify();
                            },
                            cx,
                        ))
                    })
                    .child(
                        div()
                            .id("lib-chip-reset-all")
                            .px(px(6.0))
                            .py(px(3.0))
                            .text_size(t.s(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_muted)
                            .cursor_pointer()
                            .hover(move |s| s.text_color(text_primary))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.library_filter.media_type = None;
                                this.library_filter.collection_id = None;
                                this.library_filter.query.clear();
                                cx.notify();
                            }))
                            .child("Temizle"),
                    ),
            )
        })
        // 4. Spacious Artwork-First Poster Grid (>= 85% pure cinema artwork, O(1) paginated!)
        .child(
            div()
                .id("library-scroll-root")
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .overflow_hidden()
                .track_scroll(app.library_scroll.handle())
                .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                    if this.library_scroll.on_vertical_wheel(ev) {
                        this.dismiss_hover_stage_if_unpinned(cx);
                        this.maybe_expand_library_visible_limit(cx);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .w_full()
                        .flex_shrink_0()
                        .px(t.s(28.0))
                        .py(t.s(22.0))
                        .pb(t.s(64.0))
                        .child(if entries.is_empty() {
                            div()
                                .w_full()
                                .py(t.s(84.0))
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(t.s(10.0))
                                .child(
                                    div()
                                        .text_size(t.s(16.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_primary)
                                        .child("Bu görünümde henüz içerik yok"),
                                )
                                .child(
                                    div()
                                        .max_w(t.s(460.0))
                                        .text_size(t.s(13.0))
                                        .line_height(t.s(19.5))
                                        .text_color(t.text_muted)
                                        .child(if is_auth {
                                            "Yukarıdan Stremio hesabını eşitleyebilir veya Keşfet üzerinden beğendiğin yapımları listene ekleyebilirsin."
                                        } else {
                                            "Stremio hesabını bağlayarak kütüphaneni anında çekebilir veya Keşfet'ten beğendiğin yapımları ekleyebilirsin."
                                        }),
                                )
                                .child(
                                    div()
                                        .id("lib-empty-discover-btn")
                                        .mt(t.s(6.0))
                                        .h(t.s(36.0))
                                        .px(t.s(16.0))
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
                                        .hover(move |s| s.bg(hover_control))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.navigate(Route::Discover, cx);
                                        }))
                                        .child("Keşfet'e Göz At"),
                                )
                                .into_any_element()
                        } else {
                            let (card_w, poster_h) =
                                compute_responsive_poster_card_size(app.viewport_width_px, t);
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
                                        .gap_y(t.s(22.0))
                                        .children(visible_entries.iter().enumerate().map(
                                            |(idx, entry)| {
                                                let summary = entry_to_summary(entry);
                                                let sub = entry_editorial_subtitle(entry);
                                                let progress = entry.progress_ratio();
                                                render_cinema_poster_card_sized(
                                                    &format!("lib-card-{idx}-{}", entry.id),
                                                    &summary,
                                                    (progress > 0.01).then_some(progress),
                                                    Some(sub),
                                                    card_w,
                                                    poster_h,
                                                    t,
                                                    cx,
                                                )
                                            },
                                        )),
                                )
                                .when(has_more_entries, |el| {
                                    el.child(
                                        div().flex().justify_center().pt(t.s(4.0)).child(
                                            div()
                                                .id("lib-load-more-btn")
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
                                                    this.load_more_library_items(cx);
                                                }))
                                                .child(format!(
                                                    "Daha Fazla Göster ({visible_count} / {total_entries})"
                                                )),
                                        ),
                                    )
                                })
                                .into_any_element()
                        }),
                ),
        )
        // 5. Minimalist Apple Health x Letterboxd Sinefil Watch Stats Modal
        .when(stats_modal_open, |el| {
            el.child(render_library_stats_modal(app, t, cx))
        })
        .into_any_element()
}

/// Quiet `30px` ghost trigger button opening `OpenDropdown::LibraryStatsModal`.
fn render_library_stats_trigger(
    is_open: bool,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let control_hover = t.bg_control_hover;
    let text_primary = t.text_primary;
    div()
        .id("lib-stats-modal-trigger")
        .h(t.s(30.0))
        .px(t.s(11.0))
        .rounded(px(8.0))
        .bg(if is_open {
            t.bg_control_hover
        } else {
            rgba(0x00000000)
        })
        .border_1()
        .border_color(if is_open {
            t.border_subtle
        } else {
            t.border_hairline
        })
        .flex()
        .items_center()
        .justify_center()
        .text_size(t.s(12.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if is_open {
            t.text_primary
        } else {
            t.text_secondary
        })
        .cursor_pointer()
        .hover(move |s| s.bg(control_hover).text_color(text_primary))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
            }),
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.toggle_dropdown(OpenDropdown::LibraryStatsModal, cx);
        }))
        .child("İstatistikler")
        .into_any_element()
}

/// Slim 52px Single-Row Stremio Connect Hairline Bar shown in Guest Mode (ZERO bulky 160px card!).
fn render_slim_guest_connect_bar(
    app: &AetherApp,
    show_stats_btn: bool,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let cta_hover = t.cta_bg_hover;
    let control_hover = t.bg_control_hover;
    let text_primary = t.text_primary;

    if let Some(ref link) = app.link_code {
        let spaced_code = link
            .code
            .chars()
            .map(|c| c.to_string())
            .collect::<Vec<_>>()
            .join(" ");

        return div()
            .flex_shrink_0()
            .w_full()
            .h(t.s(52.0))
            .px(t.s(28.0))
            .bg(rgba(0xffffff06))
            .border_b_1()
            .border_color(t.border_hairline)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(t.s(14.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(t.s(10.0))
                    .min_w_0()
                    .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(t.status_warn))
                    .child(
                        div()
                            .text_size(t.s(12.5))
                            .text_color(t.text_secondary)
                            .child("Onay Kodu:"),
                    )
                    .child(
                        div()
                            .text_size(t.s(15.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(t.text_primary)
                            .child(spaced_code),
                    )
                    .child(
                        div()
                            .text_size(t.s(12.0))
                            .text_color(t.text_muted)
                            .truncate()
                            .child("Tarayıcı onayı bekleniyor..."),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(t.s(8.0))
                    .flex_shrink_0()
                    .child(
                        div()
                            .id("lib-link-open-browser")
                            .h(t.s(32.0))
                            .px(t.s(13.0))
                            .rounded(px(8.0))
                            .bg(t.cta_bg)
                            .text_color(t.cta_text)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(t.s(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(move |s| s.bg(cta_hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_stremio_link_browser(cx);
                            }))
                            .child("Tarayıcıda Aç"),
                    )
                    .child(
                        div()
                            .id("lib-link-copy-code")
                            .h(t.s(30.0))
                            .px(t.s(11.0))
                            .rounded(px(8.0))
                            .bg(t.bg_control)
                            .border_1()
                            .border_color(t.border_hairline)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(t.s(11.5))
                            .text_color(t.text_primary)
                            .cursor_pointer()
                            .hover(move |s| s.bg(control_hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.copy_stremio_link_code(cx);
                            }))
                            .child("Kopyala"),
                    )
                    .child(
                        div()
                            .id("lib-link-cancel")
                            .h(t.s(30.0))
                            .px(t.s(10.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(t.s(11.5))
                            .text_color(t.text_muted)
                            .cursor_pointer()
                            .hover(move |s| s.text_color(text_primary))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_stremio_link_login(cx);
                            }))
                            .child("İptal"),
                    ),
            )
            .into_any_element();
    }

    div()
        .flex_shrink_0()
        .w_full()
        .h(t.s(52.0))
        .px(t.s(28.0))
        .bg(rgba(0xffffff05))
        .border_b_1()
        .border_color(t.border_hairline)
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(t.s(16.0))
        // Left: Quiet single-line prompt
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(10.0))
                .flex_1()
                .min_w_0()
                .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(t.accent))
                .child(
                    div()
                        .text_size(t.s(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text_primary)
                        .truncate()
                        .child("Stremio kütüphaneni ve eklentilerini eşitle"),
                )
                .when_some(app.link_status_msg.as_ref(), |el, msg| {
                    el.child(
                        div()
                            .text_size(t.s(11.5))
                            .text_color(t.text_muted)
                            .truncate()
                            .child(format!("· {msg}")),
                    )
                }),
        )
        // Right: Inline Filter Input + Optional Quiet `İstatistikler` + Pure-white `Tarayıcı ile Bağlan` + frosted `E-posta ile Giriş`
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(8.0))
                .flex_shrink_0()
                .child(render_library_search_input(
                    app,
                    t.s(164.0),
                    t.s(32.0),
                    t,
                    cx,
                ))
                .when(show_stats_btn, |row| {
                    row.child(render_library_stats_trigger(
                        app.open_dropdown == OpenDropdown::LibraryStatsModal,
                        t,
                        cx,
                    ))
                })
                .child(
                    div()
                        .id("lib-stremio-link-start")
                        .h(t.s(32.0))
                        .px(t.s(14.0))
                        .rounded(px(8.0))
                        .bg(t.cta_bg)
                        .text_color(t.cta_text)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(t.s(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .hover(move |s| s.bg(cta_hover))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.start_stremio_link_login(cx);
                        }))
                        .child(if app.link_polling {
                            "Hazırlanıyor..."
                        } else {
                            "Tarayıcı ile Bağlan"
                        }),
                )
                .child(
                    div()
                        .id("lib-stremio-email-open")
                        .h(t.s(32.0))
                        .px(t.s(13.0))
                        .rounded(px(8.0))
                        .bg(t.bg_control)
                        .border_1()
                        .border_color(t.border_subtle)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(t.s(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text_primary)
                        .cursor_pointer()
                        .hover(move |s| s.bg(control_hover))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_stremio_email_modal(window, cx);
                        }))
                        .child("E-posta ile Giriş"),
                ),
        )
        .into_any_element()
}

/// Compact inline filter input placed in the spacious top Library header bar (never crowding the 7-tab toolbar!).
fn render_library_search_input(
    app: &AetherApp,
    width: gpui::Pixels,
    height: gpui::Pixels,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let search_focused = app.active_input == ActiveInput::LibrarySearch;
    let hover_control = t.bg_control_hover;

    div()
        .id("lib-search-input")
        .w(width)
        .h(height)
        .px(t.s(10.0))
        .rounded(px(8.0))
        .bg(t.bg_control)
        .border_1()
        .border_color(if search_focused {
            t.border_focus
        } else {
            t.border_hairline
        })
        .flex()
        .flex_row()
        .items_center()
        .gap(px(7.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_control))
        .on_click(cx.listener(|this, _, window, cx| {
            this.close_dropdown(cx);
            this.focus_input(ActiveInput::LibrarySearch, window, cx);
        }))
        .child(icon_search_glass(t.s(12.5), t.text_secondary))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(t.s(12.0))
                .text_color(if app.library_filter.query.is_empty() {
                    t.text_secondary
                } else {
                    t.text_primary
                })
                .truncate()
                .child(if app.library_filter.query.is_empty() {
                    "Filtrele...".to_string()
                } else if search_focused {
                    format!("{}|", app.library_filter.query)
                } else {
                    app.library_filter.query.clone()
                }),
        )
        .when(!app.library_filter.query.is_empty(), |el| {
            el.child(
                div()
                    .id("lib-search-clear")
                    .p(px(2.0))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.library_filter.query.clear();
                        cx.notify();
                    }))
                    .child(icon_close(t.s(9.5), t.text_muted)),
            )
        })
        .into_any_element()
}

/// Compact header status + inline filter + quiet `İstatistikler` + `Eşitle` action when logged into Stremio Cloud.
fn render_authenticated_account_bar(
    app: &AetherApp,
    stremio_count: usize,
    show_stats_btn: bool,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let last_sync_str = app
        .config
        .last_stremio_sync
        .map(format_relative_time_tr)
        .unwrap_or_else(|| "Henüz eşitlenmedi".to_string());
    let control_hover = t.bg_control_hover;

    div()
        .flex_shrink_0()
        .w_full()
        .h(t.s(44.0))
        .px(t.s(28.0))
        .border_b_1()
        .border_color(t.border_hairline)
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(t.s(14.0))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(14.0))
                .min_w_0()
                .child(
                    div()
                        .text_size(t.s(18.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_primary)
                        .child("Kütüphane"),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(7.0))
                        .min_w_0()
                        .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(t.status_ok))
                        .child(
                            div()
                                .text_size(t.s(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_secondary)
                                .truncate()
                                .child(app.session.display_username()),
                        )
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .text_color(t.text_muted)
                                .child(format!("· {stremio_count} öğe · {last_sync_str}")),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(8.0))
                .flex_shrink_0()
                .child(render_library_search_input(
                    app,
                    t.s(210.0),
                    t.s(30.0),
                    t,
                    cx,
                ))
                .when(show_stats_btn, |row| {
                    row.child(render_library_stats_trigger(
                        app.open_dropdown == OpenDropdown::LibraryStatsModal,
                        t,
                        cx,
                    ))
                })
                .child(
                    div()
                        .id("lib-stremio-refresh-btn")
                        .h(t.s(30.0))
                        .px(t.s(12.0))
                        .rounded(px(8.0))
                        .bg(t.bg_control)
                        .border_1()
                        .border_color(t.border_subtle)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(t.s(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text_primary)
                        .cursor_pointer()
                        .hover(move |s| s.bg(control_hover))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.sync_stremio_account(cx);
                        }))
                        .child(if app.login_busy || app.stremio_sync_busy {
                            "Eşitleniyor..."
                        } else {
                            "Eşitle"
                        }),
                ),
        )
        .into_any_element()
}

/// Crisp centered Apple Modal Popover for Stremio Email & Password login (`OpenDropdown::StremioEmailModal`).
/// Rendered at root overlay level so Kütüphane stays clean and uncluttered!
pub fn render_stremio_email_modal(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> Option<AnyElement> {
    if app.open_dropdown != OpenDropdown::StremioEmailModal {
        return None;
    }

    let email_focused = app.active_input == ActiveInput::LoginEmail;
    let pass_focused = app.active_input == ActiveInput::LoginPassword;
    let masked_pw: String = "*".repeat(app.login_password.chars().count());
    let cta_hover = t.cta_bg_hover;
    let hover_surface = t.bg_surface_hover;

    Some(
        div()
            .id("stremio-email-modal-backdrop")
            .absolute()
            .inset_0()
            .bg(t.bg_scrim)
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| {
                this.close_dropdown(cx);
            }))
            .child(
                div()
                    .id("stremio-email-modal-card")
                    .w(t.s(416.0))
                    .max_w(gpui::relative(0.92))
                    .rounded(px(16.0))
                    .bg(t.bg_popover)
                    .border_1()
                    .border_color(t.border_strong)
                    .shadow(t.modal_shadow())
                    .p(t.s(22.0))
                    .flex()
                    .flex_col()
                    .gap(t.s(16.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| {
                            cx.stop_propagation();
                        }),
                    )
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }))
                    // Modal Header
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_start()
                            .justify_between()
                            .gap(t.s(12.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .text_size(t.s(17.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.text_primary)
                                            .child("Stremio ile Giriş"),
                                    )
                                    .child(
                                        div()
                                            .text_size(t.s(12.0))
                                            .line_height(t.s(17.5))
                                            .text_color(t.text_secondary)
                                            .child("Bulut kütüphaneni, devam ettiğin bölümleri ve eklentilerini eşitle."),
                                    ),
                            )
                            .child(
                                div()
                                    .id("stremio-email-modal-close")
                                    .w(t.s(28.0))
                                    .h(t.s(28.0))
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_surface))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_dropdown(cx);
                                    }))
                                    .child(icon_close(t.s(11.5), t.text_muted)),
                            ),
                    )
                    // Email & Password Inputs
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(t.s(10.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .text_size(t.s(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.text_secondary)
                                            .child("E-posta"),
                                    )
                                    .child(
                                        div()
                                            .id("lib-login-email-input")
                                            .w_full()
                                            .h(t.s(38.0))
                                            .px(t.s(12.0))
                                            .rounded(px(8.0))
                                            .bg(t.bg_base)
                                            .border_1()
                                            .border_color(if email_focused {
                                                t.border_focus
                                            } else {
                                                t.border_subtle
                                            })
                                            .flex()
                                            .items_center()
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.focus_input(
                                                    ActiveInput::LoginEmail,
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .child(
                                                div()
                                                    .text_size(t.s(12.5))
                                                    .text_color(if app.login_email.is_empty() {
                                                        t.text_muted
                                                    } else {
                                                        t.text_primary
                                                    })
                                                    .truncate()
                                                    .child(if app.login_email.is_empty() {
                                                        "ornek@eposta.com".to_string()
                                                    } else if email_focused {
                                                        format!("{}|", app.login_email)
                                                    } else {
                                                        app.login_email.clone()
                                                    }),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_size(t.s(11.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(t.text_secondary)
                                                    .child("Şifre"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(t.s(10.5))
                                                    .text_color(t.text_muted)
                                                    .child("Tab · Ctrl+V · Enter"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("lib-login-password-input")
                                            .w_full()
                                            .h(t.s(38.0))
                                            .px(t.s(12.0))
                                            .rounded(px(8.0))
                                            .bg(t.bg_base)
                                            .border_1()
                                            .border_color(if pass_focused {
                                                t.border_focus
                                            } else {
                                                t.border_subtle
                                            })
                                            .flex()
                                            .items_center()
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.focus_input(
                                                    ActiveInput::LoginPassword,
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .child(
                                                div()
                                                    .text_size(t.s(12.5))
                                                    .text_color(if app.login_password.is_empty() {
                                                        t.text_muted
                                                    } else {
                                                        t.text_primary
                                                    })
                                                    .truncate()
                                                    .child(if app.login_password.is_empty() {
                                                        "Şifreniz...".to_string()
                                                    } else if pass_focused {
                                                        format!("{masked_pw}|")
                                                    } else {
                                                        masked_pw
                                                    }),
                                            ),
                                    ),
                            ),
                    )
                    // Status / error message
                    .when_some(app.login_message.as_ref(), |el, msg| {
                        el.child(
                            div()
                                .text_size(t.s(11.5))
                                .text_color(t.text_secondary)
                                .child(msg.clone()),
                        )
                    })
                    // Pure-white Submit CTA
                    .child(
                        div()
                            .id("lib-login-submit-btn")
                            .w_full()
                            .h(t.s(40.0))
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
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.submit_stremio_login(cx);
                            }))
                            .child(if app.login_busy {
                                "Bağlanıyor ve Eşitleniyor..."
                            } else {
                                "Giriş Yap ve Eşitle"
                            }),
                    ),
            )
            .into_any_element(),
    )
}

/// Formats an optional average rating (1..=10) into calm Turkish notation (`"8,4 / 10"` or `"—"`).
fn format_avg_rating_tr(avg: Option<f32>) -> String {
    match avg {
        Some(v) if v.is_finite() => format!("{:.1} / 10", v).replace('.', ","),
        _ => "\u{2014}".to_string(),
    }
}

/// Renders one flat Apple Health KPI tile inside the Library Watch Stats modal.
fn render_stats_kpi_tile(
    label: &'static str,
    primary: String,
    secondary: String,
    t: &ThemeTokens,
) -> AnyElement {
    div()
        .flex_1()
        .min_w_0()
        .p(t.s(13.0))
        .rounded(px(12.0))
        .bg(rgba(0xffffff06))
        .border_1()
        .border_color(t.border_subtle)
        .flex()
        .flex_col()
        .gap(px(5.0))
        .child(
            div()
                .text_size(t.s(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text_muted)
                .truncate()
                .child(label),
        )
        .child(
            div()
                .text_size(t.s(17.5))
                .line_height(t.s(21.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.text_primary)
                .truncate()
                .child(primary),
        )
        .child(
            div()
                .text_size(t.s(11.0))
                .text_color(t.text_muted)
                .truncate()
                .child(secondary),
        )
        .into_any_element()
}

/// Minimalist Apple Health x Letterboxd Sinefil Watch Stats centered frosted modal
/// (`OpenDropdown::LibraryStatsModal`, `w(t.s(580.0))`).
fn render_library_stats_modal(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let stats = app.library_watch_stats();
    let hover_surface = t.bg_surface_hover;

    let watch_time_sub = if stats.watch_time_secondary_tr.is_empty() {
        "Yerel kayıt".to_string()
    } else {
        stats.watch_time_secondary_tr.clone()
    };
    let library_sub = format!("{} Film · {} Dizi", stats.movies_count, stats.series_count);
    let rating_primary = format_avg_rating_tr(stats.avg_rating);
    let rating_sub = format!("{} puanlama", stats.rated_count);
    let completed_sub = format!("{} Favori", stats.favorites_count);

    let status_segments: [(WatchStatus, &'static str, usize); 4] = [
        (WatchStatus::Completed, "İzledim", stats.completed_count),
        (WatchStatus::Watching, "İzliyorum", stats.watching_count),
        (WatchStatus::Planned, "İzleyeceğim", stats.planned_count),
        (WatchStatus::Dropped, "Bıraktım", stats.dropped_count),
    ];
    let status_total: usize = status_segments.iter().map(|(_, _, c)| *c).sum();

    let max_genre_count = stats
        .top_genres
        .iter()
        .map(|g| g.count)
        .max()
        .unwrap_or(1)
        .max(1);

    let show_histogram = stats.rated_count >= 5;
    let max_hist_bucket = stats.rating_histogram.iter().copied().max().unwrap_or(1).max(1);

    div()
        .id("lib-stats-modal-backdrop")
        .absolute()
        .inset_0()
        .bg(t.bg_scrim)
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .p(t.s(20.0))
        .on_click(cx.listener(|this, _, _, cx| {
            this.close_dropdown(cx);
        }))
        .child(
            div()
                .id("lib-stats-modal-card")
                .w(t.s(580.0))
                .max_w(gpui::relative(0.94))
                .max_h(gpui::relative(0.92))
                .rounded(px(16.0))
                .bg(t.bg_popover)
                .border_1()
                .border_color(t.border_strong)
                .shadow(t.modal_shadow())
                .p(t.s(24.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(t.s(18.0))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }),
                )
                .on_click(cx.listener(|_, _, _, cx| {
                    cx.stop_propagation();
                }))
                // Modal Header
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_start()
                        .justify_between()
                        .gap(t.s(12.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .text_size(t.s(17.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_primary)
                                        .child("İzleme İstatistikleri"),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(12.0))
                                        .text_color(t.text_secondary)
                                        .child("Kütüphanendeki yerel izleme özeti"),
                                ),
                        )
                        .child(
                            div()
                                .id("lib-stats-modal-close")
                                .w(t.s(28.0))
                                .h(t.s(28.0))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_surface))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.close_dropdown(cx);
                                }))
                                .child(icon_close(t.s(11.5), t.text_muted)),
                        ),
                )
                // 1. 4 Flat Apple Health KPI Tiles (equal 4-column row)
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .gap(t.s(10.0))
                        .child(render_stats_kpi_tile(
                            "Toplam İzleme",
                            stats.watch_time_primary_tr.clone(),
                            watch_time_sub,
                            t,
                        ))
                        .child(render_stats_kpi_tile(
                            "Kütüphane",
                            stats.total_items.to_string(),
                            library_sub,
                            t,
                        ))
                        .child(render_stats_kpi_tile(
                            "Ortalama Puanın",
                            rating_primary,
                            rating_sub,
                            t,
                        ))
                        .child(render_stats_kpi_tile(
                            "Tamamlanan",
                            stats.completed_count.to_string(),
                            completed_sub,
                            t,
                        )),
                )
                // 2. Status Distribution Strip (4px segmented bar + clean inline legend)
                .child(
                    div()
                        .pt(t.s(14.0))
                        .border_t_1()
                        .border_color(t.border_hairline)
                        .flex()
                        .flex_col()
                        .gap(t.s(9.0))
                        .child(
                            div()
                                .text_size(t.s(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_muted)
                                .child("DURUM DAĞILIMI"),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(4.0))
                                .rounded_full()
                                .bg(rgba(0xffffff10))
                                .overflow_hidden()
                                .flex()
                                .flex_row()
                                .when(status_total > 0, |bar| {
                                    bar.children(status_segments.iter().filter_map(
                                        |&(st, _, count)| {
                                            if count == 0 {
                                                return None;
                                            }
                                            let ratio = (count as f32) / (status_total as f32);
                                            Some(
                                                div()
                                                    .h_full()
                                                    .w(gpui::relative(ratio))
                                                    .bg(t.watch_status_color(st)),
                                            )
                                        },
                                    ))
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap(t.s(14.0))
                                .children(status_segments.iter().map(|&(st, label, count)| {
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
                                                .text_color(t.text_secondary)
                                                .child(label),
                                        )
                                        .child(
                                            div()
                                                .text_size(t.s(11.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(t.text_muted)
                                                .child(count.to_string()),
                                        )
                                })),
                        ),
                )
                // 3. Top 6 Genres (crisp 3px horizontal bars — zero pie-chart slop)
                .when(!stats.top_genres.is_empty(), |card| {
                    card.child(
                        div()
                            .pt(t.s(14.0))
                            .border_t_1()
                            .border_color(t.border_hairline)
                            .flex()
                            .flex_col()
                            .gap(t.s(10.0))
                            .child(
                                div()
                                    .text_size(t.s(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_muted)
                                    .child("ÖNE ÇIKAN TÜRLER"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(t.s(9.0))
                                    .children(stats.top_genres.iter().take(6).enumerate().map(
                                        |(idx, genre)| {
                                            let bar_ratio = ((genre.count as f32)
                                                / (max_genre_count as f32))
                                                .clamp(0.04, 1.0);
                                            let pct = (genre.ratio * 100.0).round() as u32;
                                            let fill_color = if idx == 0 {
                                                t.accent
                                            } else {
                                                rgba(0xf5f5f7cc)
                                            };
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(5.0))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .flex_row()
                                                        .items_baseline()
                                                        .justify_between()
                                                        .gap(t.s(10.0))
                                                        .child(
                                                            div()
                                                                .text_size(t.s(12.0))
                                                                .font_weight(if idx == 0 {
                                                                    FontWeight::MEDIUM
                                                                } else {
                                                                    FontWeight::NORMAL
                                                                })
                                                                .text_color(if idx == 0 {
                                                                    t.text_primary
                                                                } else {
                                                                    t.text_secondary
                                                                })
                                                                .truncate()
                                                                .child(genre.genre_tr.clone()),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_shrink_0()
                                                                .text_size(t.s(11.5))
                                                                .text_color(t.text_muted)
                                                                .child(format!(
                                                                    "{} · %{pct}",
                                                                    genre.count
                                                                )),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .w_full()
                                                        .h(px(3.0))
                                                        .rounded_full()
                                                        .bg(rgba(0xffffff10))
                                                        .overflow_hidden()
                                                        .child(
                                                            div()
                                                                .h_full()
                                                                .w(gpui::relative(bar_ratio))
                                                                .rounded_full()
                                                                .bg(fill_color),
                                                        ),
                                                )
                                        },
                                    )),
                            ),
                    )
                })
                // 4. Conditional 10-Bar Letterboxd Monochrome Rating Histogram (rated_count >= 5)
                .when(show_histogram, |card| {
                    card.child(
                        div()
                            .pt(t.s(14.0))
                            .border_t_1()
                            .border_color(t.border_hairline)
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
                                            .text_size(t.s(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.text_muted)
                                            .child("PUAN DAĞILIMI"),
                                    )
                                    .child(
                                        div()
                                            .text_size(t.s(11.0))
                                            .text_color(t.text_muted)
                                            .child(format!("{} puanlama", stats.rated_count)),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_row()
                                    .items_end()
                                    .gap(t.s(6.0))
                                    .children(stats.rating_histogram.iter().enumerate().map(
                                        |(idx, &count)| {
                                            let bar_h = if count == 0 {
                                                px(2.0)
                                            } else {
                                                let ratio =
                                                    (count as f32) / (max_hist_bucket as f32);
                                                t.s((ratio * 32.0).max(4.0))
                                            };
                                            let bar_bg = if count == 0 {
                                                rgba(0xffffff10)
                                            } else if count == max_hist_bucket {
                                                t.text_primary
                                            } else {
                                                rgba(0xf5f5f77a)
                                            };
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_col()
                                                .items_center()
                                                .gap(px(5.0))
                                                .child(
                                                    div()
                                                        .w_full()
                                                        .h(t.s(32.0))
                                                        .flex()
                                                        .flex_col()
                                                        .justify_end()
                                                        .child(
                                                            div()
                                                                .w_full()
                                                                .h(bar_h)
                                                                .rounded_t(px(3.0))
                                                                .bg(bar_bg),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(t.s(10.0))
                                                        .text_color(if count > 0 {
                                                            t.text_secondary
                                                        } else {
                                                            t.text_muted
                                                        })
                                                        .child((idx + 1).to_string()),
                                                )
                                        },
                                    )),
                            ),
                    )
                }),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::format_avg_rating_tr;

    #[test]
    fn average_rating_formats_turkish_decimal_and_dash_fallback() {
        assert_eq!(format_avg_rating_tr(Some(8.4)), "8,4 / 10");
        assert_eq!(format_avg_rating_tr(Some(10.0)), "10,0 / 10");
        assert_eq!(format_avg_rating_tr(None), "\u{2014}");
        assert_eq!(format_avg_rating_tr(Some(f32::NAN)), "\u{2014}");
    }
}
