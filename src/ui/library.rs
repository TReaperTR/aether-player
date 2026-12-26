use chrono::{DateTime, Utc};
use gpui::{
    div, img, prelude::*, px, rgba, AnyElement, Context, FontWeight, MouseButton, ObjectFit,
    ScrollEvent, SharedString,
};

use crate::api::stremio::{metahub_poster_url, parse_meta_imdb, MetaSummary};
use crate::app::{ActiveInput, AetherApp, OpenDropdown, Route};
use crate::core::library::{
    LibraryEntry, LibraryFilterTab, LibrarySort, WatchHistoryEntry, WatchStatus, MAX_WATCH_HISTORY,
};
use crate::core::translate::decode_html_entities;
use crate::ui::theme::ThemeTokens;
use crate::ui::{
    compute_responsive_grid_columns, compute_responsive_poster_card_size, format_relative_time_tr,
    icon_close, icon_play_solid, icon_plus, icon_search_glass, render_active_filter_chip,
    render_cinema_poster_card_sized, render_dropdown_trigger, render_popover_item,
    render_popover_menu, render_pro_text_input, render_text_tab, truncate_words, ProTextInputSpec,
};

/// Formats the inline undo pill shown in the `Devam Et` tab header after removing an item.
fn format_undo_remove_continue_pill_label(title: &str) -> String {
    let clean = truncate_words(&decode_html_entities(title.trim()), 22);
    format!("Kaldırıldı: {clean} · Geri Al")
}

/// Overscan rows kept mounted above and below the visible Library viewport so scrolling through
/// 848+ entries stays 120Hz silky while keeping mounted cards far under the 260-image GPU LRU cap.
const LIBRARY_VIRTUAL_OVERSCAN_ROWS: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq)]
struct LibraryVirtualWindow {
    first_row: usize,
    last_row: usize,
    top_spacer_px: f32,
    bottom_spacer_px: f32,
}

fn compute_library_virtual_window(
    total_items: usize,
    cols: usize,
    scroll_y: f32,
    viewport_h: f32,
    row_stride: f32,
    overscan: usize,
) -> Option<LibraryVirtualWindow> {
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
    Some(LibraryVirtualWindow {
        first_row,
        last_row,
        top_spacer_px,
        bottom_spacer_px,
    })
}

/// Clean 8-tab Library navigation bar (borderless text tabs — ZERO pill soup!).
const LIBRARY_TOOLBAR_TABS: &[(&str, LibraryFilterTab)] = &[
    ("Tümü", LibraryFilterTab::All),
    ("Stremio", LibraryFilterTab::StremioLibrary),
    ("Devam Et", LibraryFilterTab::ContinueWatching),
    ("İzliyorum", LibraryFilterTab::Watching),
    ("İzledim", LibraryFilterTab::Completed),
    ("İzleyeceğim", LibraryFilterTab::Planned),
    ("Favoriler", LibraryFilterTab::Favorites),
    ("Geçmiş", LibraryFilterTab::History),
];

/// Formats a chronological Watch History timestamp into concise Turkish relative phrasing:
/// `"Az önce"`, `"15 dk önce"`, `"3 sa önce"`, `"Dün"`, `"4 gün önce"`.
fn format_history_relative_time_tr(watched_at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let secs = (now - watched_at).num_seconds().max(0);
    if secs < 45 {
        "Az önce".to_string()
    } else if secs < 3600 {
        format!("{} dk önce", (secs / 60).max(1))
    } else if secs < 86_400 {
        format!("{} sa önce", secs / 3600)
    } else {
        let days = secs / 86_400;
        if days == 1 {
            "Dün".to_string()
        } else {
            format!("{days} gün önce")
        }
    }
}

/// Formats playback seconds cleanly as `MM:SS` (or `HH:MM:SS` when `>= 1 hour`).
fn format_history_mmss(secs: f64) -> String {
    let total = if secs.is_finite() && secs > 0.0 {
        secs.floor() as u64
    } else {
        0
    };
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Computes `(progress_ratio, progress_label)` for a Watch History row (`"%42 · 24:10 / 57:30"`).
fn format_history_progress_tr(position_sec: f64, duration_sec: f64) -> (Option<f32>, String) {
    if duration_sec.is_finite() && duration_sec > 1.0 && position_sec.is_finite() && position_sec >= 0.0 {
        let ratio = (position_sec / duration_sec).clamp(0.0, 1.0) as f32;
        let pct = (ratio * 100.0).round() as u32;
        let pos_str = format_history_mmss(position_sec);
        let dur_str = format_history_mmss(duration_sec);
        if pct >= 99 {
            (Some(1.0), format!("%100 · {dur_str}"))
        } else {
            (Some(ratio), format!("%{pct} · {pos_str} / {dur_str}"))
        }
    } else if position_sec.is_finite() && position_sec > 0.0 {
        (None, format_history_mmss(position_sec))
    } else {
        (None, String::new())
    }
}

/// Formats the series episode badge (`"S2 E4 · Episode Title"` or `"S2 E4"`), or `None` for movies.
fn format_history_episode_badge(entry: &WatchHistoryEntry) -> Option<String> {
    let (Some(s), Some(e)) = (entry.season, entry.episode) else {
        return None;
    };
    if s == 0 || e == 0 {
        return None;
    }
    let ep_title = entry
        .episode_title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(decode_html_entities);
    match ep_title {
        Some(title) if !title.trim().is_empty() => Some(format!("S{s} E{e} · {}", title.trim())),
        _ => Some(format!("S{s} E{e}")),
    }
}

fn history_entry_matches_filters(
    entry: &WatchHistoryEntry,
    media_type_filter: Option<&str>,
    query: &str,
) -> bool {
    if let Some(mt) = media_type_filter {
        if !entry.media_type.eq_ignore_ascii_case(mt) {
            return false;
        }
    }
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    if entry.title.to_lowercase().contains(&q) {
        return true;
    }
    if let Some(ref ep_title) = entry.episode_title {
        if ep_title.to_lowercase().contains(&q) {
            return true;
        }
    }
    if let Some(badge) = format_history_episode_badge(entry) {
        if badge.to_lowercase().contains(&q) {
            return true;
        }
    }
    false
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
/// - O(1) memoized counts & cached filtered `MetaSummary` slice + Viewport Row Virtualization for 120fps on 848+ items!
pub fn render_library(app: &AetherApp, t: &ThemeTokens, cx: &mut Context<AetherApp>) -> AnyElement {
    let counts = app.library_counts();
    let is_history_tab = app.library_filter.tab == LibraryFilterTab::History;
    let is_continue_tab = app.library_filter.tab == LibraryFilterTab::ContinueWatching;
    let summaries = app.filtered_library_summaries();
    let entries = app.filtered_library_entries();
    let total_entries = summaries.len().min(entries.len());
    let is_auth = app.session.is_authenticated();
    let is_compact_toolbar = app.viewport_width_px < 1380.0;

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

    let has_active_chips = type_non_default
        || (!is_history_tab && col_non_default)
        || !app.library_filter.query.trim().is_empty();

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
        // 2. Clean Responsive Sticky Toolbar (wraps cleanly at 1280px; OUTSIDE smooth-scroll so popovers NEVER clip!)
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
                .gap_x(t.s(12.0))
                .gap_y(t.s(6.0))
                // Left: 7 Borderless Text Tabs with subtle active underline & muted counts
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_x(if is_compact_toolbar {
                            t.s(6.0)
                        } else {
                            t.s(8.0)
                        })
                        .gap_y(px(2.0))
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
                // Right: 3 Quiet Dropdowns (Tip, Koleksiyon, Sırala) wrapping gracefully at 1280px
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(t.s(7.0))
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
                                        !is_compact_toolbar,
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
                        // Dropdown 2: Koleksiyon (hidden in chronological Watch History tab)
                        .when(!is_history_tab, |row| {
                            row.child(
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
                                            this.toggle_dropdown(
                                                OpenDropdown::LibraryCollection,
                                                cx,
                                            );
                                        },
                                        cx,
                                    ))
                                    .when(col_open, |el| {
                                        let all_sel = app.library_filter.collection_id.is_none();
                                        el.child(render_popover_menu(
                                            "lib-popover-collection",
                                            t.s(252.0),
                                            !is_compact_toolbar,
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
                                                                    format!(
                                                                        "lib-col-opt-{}",
                                                                        col.id
                                                                    ),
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
                                                                    render_pro_text_input(
                                                                        ProTextInputSpec::new(
                                                                            "lib-new-col-input",
                                                                            ActiveInput::NewCollection,
                                                                            &app.new_collection_input,
                                                                            "Liste adı...",
                                                                            app,
                                                                            t,
                                                                        )
                                                                        .height(t.s(30.0))
                                                                        .radius(px(7.0))
                                                                        .font_size(t.s(11.5))
                                                                        .px_pad(t.s(9.0))
                                                                        .bg(t.bg_base)
                                                                        .bg_focused(t.bg_base)
                                                                        .border(t.border_subtle)
                                                                        .show_clear_button(false)
                                                                        .close_dropdown_on_focus(false),
                                                                        t,
                                                                        cx,
                                                                    )
                                                                    .flex_1()
                                                                    .min_w_0(),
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
                                                                                this.close_dropdown(
                                                                                    cx,
                                                                                );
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
                                                                        this.creating_collection =
                                                                            true;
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
                        })
                        // Dropdown 3: Sırala (hidden in chronological Watch History tab)
                        .when(!is_history_tab, |row| {
                            row.child(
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
                            )
                        })
                        // Quiet Header Action: `Kaldırıldı: ... · Geri Al` undo pill (visible in Devam Et tab)
                        .when_some(
                            if is_continue_tab {
                                app.last_removed_continue.as_ref()
                            } else {
                                None
                            },
                            |row, (_, title, _)| {
                                let pill_label = format_undo_remove_continue_pill_label(title);
                                let border_strong = t.border_strong;
                                row.child(
                                    div()
                                        .id("lib-cw-undo-remove-pill")
                                        .h(t.s(30.0))
                                        .max_w(t.s(268.0))
                                        .px(t.s(11.0))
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
                                            s.bg(hover_control)
                                                .border_color(border_strong)
                                                .text_color(text_primary)
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.undo_remove_from_continue_watching(cx);
                                        }))
                                        .child(div().min_w_0().truncate().child(pill_label)),
                                )
                            },
                        )
                        // Quiet Header Action: `Geçmişi Temizle` (visible in History tab when non-empty)
                        .when(is_history_tab && !app.library.watch_history.is_empty(), |row| {
                            row.child(
                                div()
                                    .id("lib-history-clear-all-btn")
                                    .h(t.s(34.0))
                                    .px(t.s(12.0))
                                    .rounded(px(8.0))
                                    .bg(rgba(0x00000000))
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(t.s(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_secondary)
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.bg(hover_control).text_color(text_primary)
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.clear_watch_history(cx);
                                    }))
                                    .child("Geçmişi Temizle"),
                            )
                        }),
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
                    .when_some(
                        if is_history_tab {
                            None
                        } else {
                            active_col_name
                        },
                        |row, cname| {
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
        // 4. Spacious Artwork-First Virtualized Poster Grid (0 VRAM thrash on 848+ items!)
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
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .w_full()
                        .flex_shrink_0()
                        .px(t.s(28.0))
                        .pt(t.s(22.0))
                        .pb(t.s(64.0))
                        .child(if is_history_tab {
                            render_watch_history_view(app, t, cx)
                        } else if total_entries == 0 {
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
                            let cols = compute_responsive_grid_columns(app.viewport_width_px, t)
                                .max(1);
                            let (card_w, poster_h) =
                                compute_responsive_poster_card_size(app.viewport_width_px, t);

                            let handle = app.library_scroll.handle();
                            let raw_scroll_y = (-handle.offset().y.as_f32()).max(0.0);
                            let top_pad_px = t.s(22.0).as_f32();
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
                            let row_gap = (22.0 * t.factor).round();
                            let row_stride = card_height + row_gap;
                            let col_gap = t.s(16.0);

                            let window = compute_library_virtual_window(
                                total_entries,
                                cols,
                                grid_scroll_y,
                                viewport_h,
                                row_stride,
                                LIBRARY_VIRTUAL_OVERSCAN_ROWS,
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
                                    let end = (start + cols).min(total_entries);
                                    if start >= end {
                                        break;
                                    }
                                    grid_col = grid_col.child(
                                        div()
                                            .id(SharedString::from(format!("lib-vrow-{row_idx}")))
                                            .w_full()
                                            .h(px(row_stride))
                                            .flex_shrink_0()
                                            .flex()
                                            .flex_row()
                                            .items_start()
                                            .gap(col_gap)
                                            .children((start..end).map(|idx| {
                                                let summary = &summaries[idx];
                                                let entry = &entries[idx];
                                                let sub = entry_editorial_subtitle(entry);
                                                let progress = entry.progress_ratio();
                                                let card = render_cinema_poster_card_sized(
                                                    &format!("lib-card-{idx}-{}", summary.id),
                                                    summary,
                                                    (progress > 0.01).then_some(progress),
                                                    Some(sub),
                                                    card_w,
                                                    poster_h,
                                                    t,
                                                    cx,
                                                );
                                                if is_continue_tab {
                                                    let rm_id = entry.id.clone();
                                                    let rm_title =
                                                        decode_html_entities(&entry.title);
                                                    let rm_btn_id = SharedString::from(format!(
                                                        "lib-cw-remove-{idx}-{}",
                                                        entry.id
                                                    ));
                                                    div()
                                                        .relative()
                                                        .w(card_w)
                                                        .flex_shrink_0()
                                                        .group("lib-cw-card")
                                                        .child(card)
                                                        .child(
                                                            div()
                                                                .id(rm_btn_id)
                                                                .absolute()
                                                                .left(px(8.0))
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
                                                                .group_hover("lib-cw-card", |s| {
                                                                    s.opacity(1.0)
                                                                })
                                                                .hover(|s| {
                                                                    s.bg(rgba(0x1b1d26f5))
                                                                        .border_color(rgba(
                                                                            0xffffff66,
                                                                        ))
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
                                                                        this.remove_from_continue_watching_action(
                                                                            &rm_id,
                                                                            &rm_title,
                                                                            cx,
                                                                        );
                                                                    },
                                                                ))
                                                                .child(icon_close(
                                                                    t.s(11.0),
                                                                    rgba(0xf5f5f7f0),
                                                                )),
                                                        )
                                                        .into_any_element()
                                                } else {
                                                    card
                                                }
                                            })),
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

                            grid_col.into_any_element()
                        }),
                ),
        )
        // 5. Minimalist Apple Health x Letterboxd Sinefil Watch Stats Modal
        .when(stats_modal_open, |el| {
            el.child(render_library_stats_modal(app, t, cx))
        })
        .into_any_element()
}

/// Chronological Watch History list (`LibraryFilterTab::History`) with compact `42×62` posters,
/// series episode badge (`S2 E4 · Episode Title`), Turkish relative timestamps, slim progress bar
/// + `%` / `MM:SS` indicator, 1-click resume badge, and hover `×` remove action.
fn render_watch_history_view(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let hover_control = t.bg_control_hover;
    let hover_surface = t.bg_surface_hover;
    let text_primary = t.text_primary;
    let fallback_bg = t.bg_elevated;

    if app.library.watch_history.is_empty() {
        return div()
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
                    .child("İzleme Geçmişi"),
            )
            .child(
                div()
                    .max_w(t.s(500.0))
                    .text_center()
                    .text_size(t.s(13.0))
                    .line_height(t.s(19.5))
                    .text_color(t.text_muted)
                    .child("İzleme geçmişi henüz boş — bir film veya dizi başlattığınızda burada listelenir"),
            )
            .child(
                div()
                    .id("lib-history-empty-discover-btn")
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
            .into_any_element();
    }

    let media_type_filter = app.library_filter.media_type.as_deref();
    let query = app.library_filter.query.as_str();
    let visible_entries: Vec<&WatchHistoryEntry> = app
        .library
        .watch_history
        .iter()
        .take(MAX_WATCH_HISTORY)
        .filter(|entry| history_entry_matches_filters(entry, media_type_filter, query))
        .collect();

    if visible_entries.is_empty() {
        return div()
            .w_full()
            .py(t.s(72.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(t.s(10.0))
            .child(
                div()
                    .text_size(t.s(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text_primary)
                    .child("Filtreyle eşleşen geçmiş kaydı bulunamadı"),
            )
            .child(
                div()
                    .id("lib-history-reset-filter-btn")
                    .h(t.s(34.0))
                    .px(t.s(14.0))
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
                    .hover(move |s| s.bg(hover_control))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.library_filter.media_type = None;
                        this.library_filter.query.clear();
                        cx.notify();
                    }))
                    .child("Filtreleri Temizle"),
            )
            .into_any_element();
    }

    let now = Utc::now();
    let total_visible = visible_entries.len();

    div()
        .id("lib-history-list")
        .w_full()
        .max_w(t.s(1120.0))
        .flex()
        .flex_col()
        // Quiet editorial summary bar
        .child(
            div()
                .w_full()
                .pb(t.s(10.0))
                .border_b_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(t.s(12.0))
                .child(
                    div()
                        .text_size(t.s(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text_muted)
                        .child(format!("Son izlenen {total_visible} kayıt")),
                )
                .child(
                    div()
                        .text_size(t.s(11.5))
                        .text_color(t.text_muted)
                        .child("Detay için satıra, devam etmek için oynat simgesine tıklayın"),
                ),
        )
        // Chronological hairline-divided rows (strictly <= 200 items)
        .children(visible_entries.into_iter().enumerate().map(|(idx, entry)| {
            let detail_id = entry.id.clone();
            let detail_mt = entry.media_type.clone();
            let remove_id = entry.id.clone();
            let remove_season = entry.season;
            let remove_episode = entry.episode;

            let title = decode_html_entities(entry.title.trim());
            let ep_badge = format_history_episode_badge(entry);
            let media_kind = if entry.media_type.eq_ignore_ascii_case("series") {
                "Dizi"
            } else {
                "Film"
            };
            let rel_time = format_history_relative_time_tr(entry.watched_at, now);
            let (progress_ratio, progress_text) =
                format_history_progress_tr(entry.position_sec, entry.duration_sec);
            let is_completed = progress_ratio.map(|r| r >= 0.90).unwrap_or(false);

            let lib_meta = app.library.get(&entry.id);
            let poster_url = entry
                .poster
                .clone()
                .or_else(|| lib_meta.and_then(|e| e.poster.clone()))
                .or_else(|| metahub_poster_url(&entry.id));

            let resume_summary = MetaSummary {
                id: entry.id.clone(),
                media_type: entry.media_type.clone(),
                name: title.clone(),
                poster: poster_url.clone(),
                background: lib_meta.and_then(|e| e.background.clone()),
                logo: None,
                description: None,
                release_info: lib_meta.and_then(|e| e.year.clone()),
                imdb_rating: lib_meta.and_then(|e| e.imdb_rating.clone()),
                genres: lib_meta.map(|e| e.genres.clone()).unwrap_or_default(),
                runtime: lib_meta
                    .and_then(|e| e.runtime_min)
                    .map(|m| format!("{m} min")),
            };

            let row_key = format!(
                "lib-hist-row-{idx}-{}-{}-{}",
                entry.id,
                entry.season.unwrap_or(0),
                entry.episode.unwrap_or(0)
            );
            let play_btn_id = SharedString::from(format!("{row_key}-play"));
            let remove_btn_id = SharedString::from(format!("{row_key}-remove"));
            let bar_fill_color = if is_completed { t.status_ok } else { t.accent };

            div()
                .id(SharedString::from(row_key))
                .group("history-row")
                .w_full()
                .px(t.s(12.0))
                .py(t.s(10.0))
                .rounded(px(10.0))
                .border_b_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(t.s(14.0))
                .cursor_pointer()
                .hover(|s| s.bg(rgba(0xffffff08)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.close_hover_stage(cx);
                    this.open_detail(detail_mt.clone(), detail_id.clone(), cx);
                }))
                // Left: Compact 42×62 Poster Thumb + Metadata & Slim Progress Bar
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(14.0))
                        // Compact 42×62 poster thumbnail
                        .child(
                            div()
                                .flex_shrink_0()
                                .w(t.s(42.0))
                                .h(t.s(62.0))
                                .rounded(px(6.0))
                                .bg(fallback_bg)
                                .border_1()
                                .border_color(t.border_hairline)
                                .overflow_hidden()
                                .when_some(poster_url, |el, url| {
                                    el.child(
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
                        // Title + Episode Badge + Slim Progress Bar & % / MM:SS
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .flex_row()
                                        .items_baseline()
                                        .gap(t.s(8.0))
                                        .child(
                                            div()
                                                .min_w_0()
                                                .text_size(t.s(14.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.text_primary)
                                                .truncate()
                                                .child(title),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(t.s(11.0))
                                                .text_color(t.text_muted)
                                                .child(media_kind),
                                        ),
                                )
                                .when_some(ep_badge, |col, badge| {
                                    col.child(
                                        div()
                                            .text_size(t.s(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.text_secondary)
                                            .truncate()
                                            .child(badge),
                                    )
                                })
                                .when(progress_ratio.is_some() || !progress_text.is_empty(), |col| {
                                    col.child(
                                        div()
                                            .pt(px(2.0))
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(t.s(10.0))
                                            .when_some(progress_ratio, |row, ratio| {
                                                row.child(
                                                    div()
                                                        .w(t.s(148.0))
                                                        .h(px(3.0))
                                                        .rounded_full()
                                                        .bg(rgba(0xffffff18))
                                                        .overflow_hidden()
                                                        .child(
                                                            div()
                                                                .h_full()
                                                                .w(gpui::relative(ratio.max(0.02)))
                                                                .rounded_full()
                                                                .bg(bar_fill_color),
                                                        ),
                                                )
                                            })
                                            .when(!progress_text.is_empty(), |row| {
                                                row.child(
                                                    div()
                                                        .text_size(t.s(11.0))
                                                        .text_color(t.text_muted)
                                                        .child(progress_text),
                                                )
                                            }),
                                    )
                                }),
                        ),
                )
                // Right: Relative Time + 1-Click Resume Play Badge + Hover Remove (`×`)
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(10.0))
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .text_color(t.text_muted)
                                .child(rel_time),
                        )
                        // Resume Play badge
                        .child(
                            div()
                                .id(play_btn_id)
                                .w(t.s(32.0))
                                .h(t.s(32.0))
                                .rounded_full()
                                .bg(t.bg_control)
                                .border_1()
                                .border_color(t.border_subtle)
                                .flex()
                                .items_center()
                                .justify_center()
                                .pl(px(1.5))
                                .cursor_pointer()
                                .hover(move |s| {
                                    s.bg(hover_control).border_color(rgba(0xffffff4d))
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|_, _, _, cx| {
                                        cx.stop_propagation();
                                    }),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.close_hover_stage(cx);
                                    this.resume_continue_watching_item(&resume_summary, cx);
                                }))
                                .child(icon_play_solid(t.s(11.0), text_primary)),
                        )
                        // Hover-only remove (`×`) button
                        .child(
                            div()
                                .id(remove_btn_id)
                                .w(t.s(28.0))
                                .h(t.s(28.0))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .opacity(0.0)
                                .group_hover("history-row", |s| s.opacity(1.0))
                                .hover(move |s| s.bg(hover_surface))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|_, _, _, cx| {
                                        cx.stop_propagation();
                                    }),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.remove_watch_history_item(
                                        &remove_id,
                                        remove_season,
                                        remove_episode,
                                        cx,
                                    );
                                }))
                                .child(icon_close(t.s(10.5), t.text_muted)),
                        ),
                )
        }))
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
            .min_h(t.s(52.0))
            .px(t.s(28.0))
            .py(t.s(8.0))
            .bg(rgba(0xffffff06))
            .border_b_1()
            .border_color(t.border_hairline)
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_x(t.s(14.0))
            .gap_y(t.s(8.0))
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

    let search_w = if app.viewport_width_px < 1360.0 {
        t.s(152.0)
    } else {
        t.s(164.0)
    };

    div()
        .flex_shrink_0()
        .w_full()
        .min_h(t.s(52.0))
        .px(t.s(28.0))
        .py(t.s(8.0))
        .bg(rgba(0xffffff05))
        .border_b_1()
        .border_color(t.border_hairline)
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x(t.s(14.0))
        .gap_y(t.s(8.0))
        // Left: Standardized 19px Semibold title + quiet single-line Stremio connect prompt
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(12.0))
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(t.s(19.0))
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
                        .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(t.accent))
                        .child(
                            div()
                                .text_size(t.s(12.0))
                                .text_color(t.text_secondary)
                                .truncate()
                                .child("Stremio ile eşitle"),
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
                ),
        )
        // Right: Inline Filter Input + Optional Quiet `İstatistikler` + Pure-white `Tarayıcı ile Bağlan` + frosted `E-posta ile Giriş`
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(t.s(8.0))
                .child(render_library_search_input(
                    app,
                    search_w,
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

    render_pro_text_input(
        ProTextInputSpec::new(
            "lib-search-input",
            ActiveInput::LibrarySearch,
            &app.library_filter.query,
            "Filtrele...",
            app,
            t,
        )
        .height(height)
        .radius(px(8.0))
        .font_size(t.s(12.0))
        .px_pad(t.s(10.0))
        .bg(t.bg_control)
        .bg_focused(t.bg_elevated)
        .border(t.border_hairline)
        .leading_icon(icon_search_glass(
            t.s(12.5),
            if search_focused {
                t.text_primary
            } else {
                t.text_secondary
            },
        ))
        .show_clear_button(true)
        .close_dropdown_on_focus(true),
        t,
        cx,
    )
    .w(width)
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

    let search_w = if app.viewport_width_px < 1360.0 {
        t.s(176.0)
    } else {
        t.s(210.0)
    };

    div()
        .flex_shrink_0()
        .w_full()
        .min_h(t.s(44.0))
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
        .gap_y(t.s(6.0))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(14.0))
                .min_w_0()
                .child(
                    div()
                        .text_size(t.s(19.0))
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
                .flex_wrap()
                .items_center()
                .gap(t.s(8.0))
                .child(render_library_search_input(
                    app,
                    search_w,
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
                                        render_pro_text_input(
                                            ProTextInputSpec::new(
                                                "lib-login-email-input",
                                                ActiveInput::LoginEmail,
                                                &app.login_email,
                                                "ornek@eposta.com",
                                                app,
                                                t,
                                            )
                                            .height(t.s(38.0))
                                            .radius(px(8.0))
                                            .font_size(t.s(12.5))
                                            .px_pad(t.s(12.0))
                                            .bg(t.bg_base)
                                            .bg_focused(t.bg_base)
                                            .border(t.border_subtle)
                                            .show_clear_button(true)
                                            .close_dropdown_on_focus(false),
                                            t,
                                            cx,
                                        )
                                        .w_full(),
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
                                        render_pro_text_input(
                                            ProTextInputSpec::new(
                                                "lib-login-password-input",
                                                ActiveInput::LoginPassword,
                                                &app.login_password,
                                                "Şifreniz...",
                                                app,
                                                t,
                                            )
                                            .height(t.s(38.0))
                                            .radius(px(8.0))
                                            .font_size(t.s(12.5))
                                            .px_pad(t.s(12.0))
                                            .bg(t.bg_base)
                                            .bg_focused(t.bg_base)
                                            .border(t.border_subtle)
                                            .masked(true)
                                            .show_clear_button(true)
                                            .close_dropdown_on_focus(false),
                                            t,
                                            cx,
                                        )
                                        .w_full(),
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
    use super::{
        compute_library_virtual_window, format_avg_rating_tr, format_history_episode_badge,
        format_history_progress_tr, format_history_relative_time_tr,
        format_undo_remove_continue_pill_label, history_entry_matches_filters,
        LIBRARY_TOOLBAR_TABS,
    };
    use crate::core::library::{LibraryFilterTab, WatchHistoryEntry};
    use chrono::{Duration, Utc};

    #[test]
    fn average_rating_formats_turkish_decimal_and_dash_fallback() {
        assert_eq!(format_avg_rating_tr(Some(8.4)), "8,4 / 10");
        assert_eq!(format_avg_rating_tr(Some(10.0)), "10,0 / 10");
        assert_eq!(format_avg_rating_tr(None), "\u{2014}");
        assert_eq!(format_avg_rating_tr(Some(f32::NAN)), "\u{2014}");
    }

    #[test]
    fn watch_history_tab_and_turkish_formatters_work_cleanly() {
        assert!(LIBRARY_TOOLBAR_TABS
            .iter()
            .any(|&(lbl, tab)| lbl == "Geçmiş" && tab == LibraryFilterTab::History));

        let now = Utc::now();
        assert_eq!(
            format_history_relative_time_tr(now - Duration::seconds(20), now),
            "Az önce"
        );
        assert_eq!(
            format_history_relative_time_tr(now - Duration::minutes(15), now),
            "15 dk önce"
        );
        assert_eq!(
            format_history_relative_time_tr(now - Duration::hours(3), now),
            "3 sa önce"
        );
        assert_eq!(
            format_history_relative_time_tr(now - Duration::hours(26), now),
            "Dün"
        );
        assert_eq!(
            format_history_relative_time_tr(now - Duration::days(4), now),
            "4 gün önce"
        );

        let (ratio, label) = format_history_progress_tr(1450.0, 3450.0);
        assert!((ratio.unwrap_or(0.0) - (1450.0 / 3450.0)).abs() < 0.001);
        assert_eq!(label, "%42 · 24:10 / 57:30");

        let (done_ratio, done_label) = format_history_progress_tr(5400.0, 5400.0);
        assert_eq!(done_ratio, Some(1.0));
        assert_eq!(done_label, "%100 · 01:30:00");

        let series_item = WatchHistoryEntry {
            id: "tt0903747".to_string(),
            media_type: "series".to_string(),
            title: "Breaking Bad".to_string(),
            poster: None,
            season: Some(2),
            episode: Some(4),
            episode_title: Some("Down &amp; Out".to_string()),
            position_sec: 1450.0,
            duration_sec: 3450.0,
            watched_at: now,
        };
        assert_eq!(
            format_history_episode_badge(&series_item).as_deref(),
            Some("S2 E4 · Down & Out")
        );
        assert!(history_entry_matches_filters(
            &series_item,
            Some("series"),
            "breaking"
        ));
        assert!(!history_entry_matches_filters(
            &series_item,
            Some("movie"),
            ""
        ));

        let movie_item = WatchHistoryEntry {
            season: None,
            episode: None,
            episode_title: None,
            media_type: "movie".to_string(),
            ..series_item
        };
        assert_eq!(format_history_episode_badge(&movie_item), None);
    }

    #[test]
    fn library_virtual_window_keeps_848_items_below_gpu_lru_cap() {
        let total_items: usize = 848;
        let cols: usize = 8;
        let total_rows = total_items.div_ceil(cols); // 106
        let stride = 357.0;

        // Top of 848-item library
        let top = compute_library_virtual_window(total_items, cols, 0.0, 900.0, stride, 2)
            .expect("window");
        assert_eq!(top.first_row, 0);
        assert_eq!(top.last_row, 5);
        assert_eq!(top.top_spacer_px, 0.0);
        let mounted_top = top.last_row - top.first_row + 1;
        assert!(mounted_top * cols < 100, "must stay far below 260-image LRU cap");
        assert!(
            ((top.top_spacer_px + mounted_top as f32 * stride + top.bottom_spacer_px)
                - (total_rows as f32 * stride))
                .abs()
                < 0.01
        );

        // Deep mid-scroll (~row 60)
        let mid = compute_library_virtual_window(total_items, cols, 21420.0, 900.0, stride, 2)
            .expect("window");
        assert_eq!(mid.first_row, 58);
        assert_eq!(mid.last_row, 65);
        let mounted_mid = mid.last_row - mid.first_row + 1;
        assert!(mounted_mid * cols < 100, "must stay far below 260-image LRU cap");
        assert!(
            ((mid.top_spacer_px + mounted_mid as f32 * stride + mid.bottom_spacer_px)
                - (total_rows as f32 * stride))
                .abs()
                < 0.01
        );

        // Bottom overscroll clamp
        let end = compute_library_virtual_window(total_items, cols, 99999.0, 900.0, stride, 2)
            .expect("window");
        assert_eq!(end.first_row, total_rows - 1);
        assert_eq!(end.last_row, total_rows - 1);
        assert_eq!(end.bottom_spacer_px, 0.0);
    }

    #[test]
    fn library_continue_undo_pill_formats_cleanly() {
        assert_eq!(
            format_undo_remove_continue_pill_label("Breaking &amp; Bad"),
            "Kaldırıldı: Breaking & Bad · Geri Al"
        );
    }
}
