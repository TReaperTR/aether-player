use chrono::{Datelike, Local, NaiveDate};
use gpui::{
    div, img, linear_color_stop, linear_gradient, prelude::*, px, rgb, rgba, AnyElement, Context,
    FontWeight, MouseButton, ObjectFit, Pixels, ScrollEvent, SharedString,
};

use crate::api::stremio::{metahub_background_url, DiscoverSort, DiscoverYearRange, MetaSummary};
use crate::app::AetherApp;
use crate::core::calendar::{
    turkish_month_short, turkish_weekday_short, CalendarBucket, CalendarDaySummary,
    CalendarEpisodeItem, CalendarSchedule,
};
use crate::core::translate::decode_html_entities;
use crate::ui::theme::ThemeTokens;
use crate::ui::{
    icon_check, icon_close, icon_nav_calendar, icon_play_solid, sanitize_synopsis_source,
    truncate_words,
};

/// Computes responsive widescreen 16:9 episode still grid metrics `(cols, card_w, still_h)`:
/// - `vw < 1720px` -> 3 columns
/// - `vw >= 1720px` -> 4 columns
/// Exact 16:9 ratio (`still_h = card_w * 0.5625`), matching `detail.rs` episode card geometry.
fn compute_calendar_grid_metrics(viewport_w: f32, t: &ThemeTokens) -> (usize, Pixels, Pixels) {
    let effective_vw = if viewport_w.is_finite() && viewport_w >= 400.0 {
        viewport_w
    } else {
        1440.0
    };
    let cols: usize = if effective_vw >= 1720.0 { 4 } else { 3 };
    let sidebar_w = (204.0 * t.factor).round();
    let horiz_pad = 2.0 * (28.0 * t.factor).round();
    let gap = (20.0 * t.factor).round();
    let avail = (effective_vw - sidebar_w - horiz_pad).max(360.0);
    let card_w = ((avail - 2.0 - gap * (cols as f32 - 1.0)) / cols as f32)
        .floor()
        .max((200.0 * t.factor).round());
    let still_h = (card_w * 0.5625).round();
    (cols, px(card_w), px(still_h))
}

fn format_selected_day_heading(date: NaiveDate, today: NaiveDate) -> String {
    let base = format!(
        "{} {} · {}",
        date.day(),
        turkish_month_short(date.month()),
        turkish_weekday_short(date.weekday())
    );
    if date == today {
        format!("{base} (Bugün)")
    } else {
        base
    }
}

/// Renders the Apple TV+ x Simkl x Infuse 8 Live Series Release Calendar (`Route::Calendar`).
/// - 120fps `SmoothScrollState` (`app.calendar_scroll`) with zero nested scrollboxes
/// - Compact `48px` header with quiet `"İzlenenleri Gizle"` toggle & `"Yenile"` trigger
/// - Interactive 7-day (`Pzt..Paz`) week strip with subtle dot indicators
/// - Responsive 3-col (`<1720px`) / 4-col (`>=1720px`) borderless 16:9 episode still cards
pub fn render_calendar(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let (cols, _card_w, still_h) = compute_calendar_grid_metrics(app.viewport_width_px, t);
    let schedule = app.calendar_schedule.as_ref();
    let tracked_count = schedule.map(|s| s.tracked_series_count).unwrap_or(0);
    let is_initial_loading = app.calendar_loading && schedule.is_none();
    let is_zero_tracked = !app.calendar_loading
        && schedule
            .map(|s| s.tracked_series_count == 0 && s.is_empty())
            .unwrap_or(true);

    let today = Local::now().date_naive();

    div()
        .id("calendar-scroll-root")
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_hidden()
        .track_scroll(app.calendar_scroll.handle())
        .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
            if this.calendar_scroll.on_vertical_wheel(ev) {
                this.note_scroll_activity();
                cx.notify();
            }
        }))
        .child(
            div()
                .w_full()
                .px(t.s(28.0))
                .pt(t.s(18.0))
                .pb(t.s(56.0))
                .flex()
                .flex_col()
                .gap(t.s(22.0))
                // 1. Compact 48px Header
                .child(render_calendar_header(
                    app,
                    tracked_count,
                    schedule.is_some(),
                    t,
                    cx,
                ))
                // 2. Main Body: Initial Skeleton / Guest Empty State / Week Strip + Buckets
                .child(if is_initial_loading {
                    render_calendar_skeleton(cols, still_h, t)
                } else if is_zero_tracked {
                    render_calendar_zero_tracked_empty(t, cx)
                } else if let Some(sched) = schedule {
                    render_calendar_loaded_body(app, sched, today, cols, still_h, t, cx)
                } else {
                    render_calendar_zero_tracked_empty(t, cx)
                }),
        )
        .into_any_element()
}

fn render_calendar_header(
    app: &AetherApp,
    tracked_count: usize,
    has_schedule: bool,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let hover_bg = t.bg_control_hover;
    let hover_border = t.border_strong;
    let hide_watched = app.calendar_hide_watched;

    let tracked_label = if has_schedule {
        Some(format!("{tracked_count} dizi takip ediliyor"))
    } else if app.calendar_loading {
        Some("Takvim hazırlanıyor...".to_string())
    } else {
        None
    };

    div()
        .w_full()
        .min_h(t.s(48.0))
        .pb(t.s(12.0))
        .border_b_1()
        .border_color(t.border_hairline)
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x(t.s(16.0))
        .gap_y(t.s(8.0))
        // Left: Title + muted tracked series count
        .child(
            div()
                .flex()
                .flex_row()
                .items_baseline()
                .gap(t.s(12.0))
                .min_w_0()
                .child(
                    div()
                        .text_size(t.s(22.0))
                        .line_height(t.s(26.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(t.text_primary)
                        .child("Takvim"),
                )
                .when_some(tracked_label, |row, lbl| {
                    row.child(
                        div()
                            .text_size(t.s(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_muted)
                            .truncate()
                            .child(lbl),
                    )
                }),
        )
        // Right: Quiet "İzlenenleri Gizle" toggle + "Yenile" button
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(8.0))
                .child(
                    div()
                        .id("calendar-hide-watched-btn")
                        .h(t.s(32.0))
                        .px(t.s(12.0))
                        .rounded(px(8.0))
                        .bg(if hide_watched {
                            rgba(0xffffff14)
                        } else {
                            t.bg_control
                        })
                        .border_1()
                        .border_color(if hide_watched {
                            t.border_strong
                        } else {
                            t.border_hairline
                        })
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(t.s(12.0))
                        .font_weight(if hide_watched {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if hide_watched {
                            t.text_primary
                        } else {
                            t.text_secondary
                        })
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_calendar_hide_watched(cx);
                        }))
                        .when(hide_watched, |btn| {
                            btn.child(icon_check(t.s(11.0), t.cta_bg))
                        })
                        .child("İzlenenleri Gizle"),
                )
                .child(
                    div()
                        .id("calendar-refresh-btn")
                        .h(t.s(32.0))
                        .px(t.s(12.0))
                        .rounded(px(8.0))
                        .bg(t.bg_control)
                        .border_1()
                        .border_color(t.border_hairline)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(t.s(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text_primary)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.refresh_calendar_schedule(true, cx);
                        }))
                        .child(if app.calendar_loading {
                            "Yenileniyor..."
                        } else {
                            "Yenile"
                        }),
                ),
        )
        .into_any_element()
}

fn render_calendar_loaded_body(
    app: &AetherApp,
    schedule: &CalendarSchedule,
    today: NaiveDate,
    cols: usize,
    still_h: Pixels,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let mut container = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(t.s(26.0))
        // Interactive 7-Day Week Strip (`Pzt..Paz`)
        .child(render_week_strip(
            &schedule.week_strip,
            app.calendar_selected_day,
            t,
            cx,
        ));

    if let Some(selected_day) = app.calendar_selected_day {
        let filtered_eps = schedule.episodes_on_date(selected_day, app.calendar_hide_watched);
        let all_on_day = schedule.episodes_on_date(selected_day, false).len();
        let heading = format_selected_day_heading(selected_day, today);
        let count_note = if filtered_eps.is_empty() {
            None
        } else {
            Some(format!("{} bölüm", filtered_eps.len()))
        };

        container = container.child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(t.s(16.0))
                .child(render_section_header(
                    heading,
                    count_note,
                    None,
                    true,
                    t,
                    cx,
                ))
                .child(if filtered_eps.is_empty() {
                    render_selected_day_empty(
                        app.calendar_hide_watched && all_on_day > 0,
                        t,
                        cx,
                    )
                } else {
                    render_episode_grid(app, &filtered_eps, cols, still_h, "day", t, cx)
                }),
        );

        return container.into_any_element();
    }

    // Default bucketed view in exact order:
    // 1. Yeni Yayınlandı (Son 7 Gün)
    // 2. Bu Hafta & Yaklaşanlar (+ quiet far_future_count note)
    // 3. Son Yayınlananlar (Son 30 Gün)
    let filter_ep = |ep: &&CalendarEpisodeItem| !app.calendar_hide_watched || !ep.is_watched;
    let recent: Vec<&CalendarEpisodeItem> = schedule.recent_7d.iter().filter(filter_ep).collect();
    let upcoming: Vec<&CalendarEpisodeItem> =
        schedule.upcoming_60d.iter().filter(filter_ep).collect();
    let catchup: Vec<&CalendarEpisodeItem> =
        schedule.catchup_30d.iter().filter(filter_ep).collect();

    let all_filtered_empty = recent.is_empty() && upcoming.is_empty() && catchup.is_empty();

    if all_filtered_empty {
        if app.calendar_hide_watched && !schedule.is_empty() {
            container = container.child(render_all_watched_empty(t, cx));
        } else {
            container = container.child(render_no_upcoming_episodes_empty(
                schedule.tracked_series_count,
                schedule.far_future_count,
                t,
                cx,
            ));
        }
        return container.into_any_element();
    }

    if !recent.is_empty() {
        container = container.child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(t.s(16.0))
                .child(render_section_header(
                    CalendarBucket::Recent7Days.label_tr().to_string(),
                    Some(format!("{} bölüm", recent.len())),
                    None,
                    false,
                    t,
                    cx,
                ))
                .child(render_episode_grid(
                    app, &recent, cols, still_h, "recent", t, cx,
                )),
        );
    }

    if !upcoming.is_empty() {
        let far_note = if schedule.far_future_count > 0 {
            Some(format!("+{} daha ileride", schedule.far_future_count))
        } else {
            None
        };
        container = container.child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(t.s(16.0))
                .child(render_section_header(
                    CalendarBucket::Upcoming60Days.label_tr().to_string(),
                    Some(format!("{} bölüm", upcoming.len())),
                    far_note,
                    false,
                    t,
                    cx,
                ))
                .child(render_episode_grid(
                    app, &upcoming, cols, still_h, "upcoming", t, cx,
                )),
        );
    }

    if !catchup.is_empty() {
        container = container.child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(t.s(16.0))
                .child(render_section_header(
                    CalendarBucket::Catchup30Days.label_tr().to_string(),
                    Some(format!("{} bölüm", catchup.len())),
                    None,
                    false,
                    t,
                    cx,
                ))
                .child(render_episode_grid(
                    app, &catchup, cols, still_h, "catchup", t, cx,
                )),
        );
    }

    if upcoming.is_empty() && schedule.far_future_count > 0 {
        container = container.child(
            div()
                .pt(t.s(4.0))
                .border_t_1()
                .border_color(t.border_hairline)
                .text_size(t.s(12.0))
                .text_color(t.text_muted)
                .child(format!(
                    "+{} daha ileride planlanan bölüm var",
                    schedule.far_future_count
                )),
        );
    }

    container.into_any_element()
}

fn render_week_strip(
    days: &[CalendarDaySummary],
    selected_day: Option<NaiveDate>,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let hover_bg = t.bg_control_hover;
    let hover_border = t.border_subtle;
    let text_primary = t.text_primary;

    div()
        .w_full()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(t.s(12.0))
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(t.s(8.0))
                .children(days.iter().copied().map(|day| {
                    let is_selected = selected_day == Some(day.date);
                    let next_day = if is_selected { None } else { Some(day.date) };

                    let bg = if is_selected {
                        rgba(0xffffff1a)
                    } else if day.is_today {
                        rgba(0xffffff0b)
                    } else {
                        t.bg_control
                    };
                    let border = if is_selected {
                        rgba(0xffffff42)
                    } else if day.is_today {
                        t.border_subtle
                    } else {
                        t.border_hairline
                    };
                    let weekday_color = if is_selected || day.is_today {
                        t.text_primary
                    } else {
                        t.text_muted
                    };
                    let num_color = if is_selected || day.is_today || day.count > 0 {
                        t.text_primary
                    } else {
                        t.text_secondary
                    };

                    div()
                        .id(SharedString::from(format!("calendar-day-{}", day.date)))
                        .w(t.s(82.0))
                        .h(t.s(60.0))
                        .rounded(px(10.0))
                        .bg(bg)
                        .border_1()
                        .border_color(border)
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(2.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_calendar_day(next_day, cx);
                        }))
                        .child(
                            div()
                                .text_size(t.s(10.5))
                                .font_weight(if is_selected || day.is_today {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(weekday_color)
                                .child(day.weekday_short_tr),
                        )
                        .child(
                            div()
                                .text_size(t.s(16.0))
                                .line_height(t.s(19.0))
                                .font_weight(if is_selected || day.is_today {
                                    FontWeight::BOLD
                                } else {
                                    FontWeight::SEMIBOLD
                                })
                                .text_color(num_color)
                                .child(day.day_num.to_string()),
                        )
                        .child(
                            div()
                                .h(px(6.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(day.count > 0, |slot| {
                                    slot.child(
                                        div()
                                            .w(px(5.0))
                                            .h(px(5.0))
                                            .rounded_full()
                                            .bg(if day.has_unwatched {
                                                t.accent
                                            } else {
                                                t.text_muted
                                            }),
                                    )
                                }),
                        )
                })),
        )
        .when(selected_day.is_some(), |bar| {
            bar.child(
                div()
                    .id("calendar-all-days-btn")
                    .h(t.s(30.0))
                    .px(t.s(11.0))
                    .rounded(px(8.0))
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
                    .hover(move |s| s.bg(hover_bg).text_color(text_primary))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.select_calendar_day(None, cx);
                    }))
                    .child("Tüm Günler")
                    .child(icon_close(t.s(9.5), t.text_muted)),
            )
        })
        .into_any_element()
}

fn render_section_header(
    title: String,
    count_label: Option<String>,
    far_future_note: Option<String>,
    show_clear_day_link: bool,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let text_primary = t.text_primary;

    div()
        .w_full()
        .pb(t.s(8.0))
        .border_b_1()
        .border_color(t.border_hairline)
        .flex()
        .flex_row()
        .items_baseline()
        .justify_between()
        .gap(t.s(12.0))
        .child(
            div()
                .flex()
                .flex_row()
                .items_baseline()
                .gap(t.s(10.0))
                .min_w_0()
                .child(
                    div()
                        .text_size(t.s(17.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_primary)
                        .truncate()
                        .child(title),
                )
                .when_some(count_label, |row, cnt| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .text_size(t.s(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_muted)
                            .child(cnt),
                    )
                })
                .when_some(far_future_note, |row, note| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .text_size(t.s(11.5))
                            .text_color(t.text_muted)
                            .child(format!("· {note}")),
                    )
                }),
        )
        .when(show_clear_day_link, |hdr| {
            hdr.child(
                div()
                    .id("calendar-section-clear-day")
                    .flex_shrink_0()
                    .text_size(t.s(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.text_secondary)
                    .cursor_pointer()
                    .hover(move |s| s.text_color(text_primary))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.select_calendar_day(None, cx);
                    }))
                    .child("Tüm Günler"),
            )
        })
        .into_any_element()
}

fn render_episode_grid(
    app: &AetherApp,
    episodes: &[&CalendarEpisodeItem],
    cols: usize,
    still_h: Pixels,
    scope: &'static str,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let row_gap = t.s(20.0);
    let mut rows: Vec<AnyElement> = Vec::new();

    for (row_idx, chunk) in episodes.chunks(cols).enumerate() {
        let missing_slots = cols.saturating_sub(chunk.len());
        let mut row = div()
            .w_full()
            .flex()
            .flex_row()
            .items_start()
            .gap(row_gap);

        for (col_idx, ep) in chunk.iter().enumerate() {
            let card_idx = row_idx * cols + col_idx;
            row = row.child(render_calendar_episode_card(
                app, ep, still_h, scope, card_idx, t, cx,
            ));
        }
        for _ in 0..missing_slots {
            row = row.child(div().flex_1().min_w_0());
        }
        rows.push(row.into_any_element());
    }

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(t.s(24.0))
        .children(rows)
        .into_any_element()
}

fn calendar_episode_to_summary(ep: &CalendarEpisodeItem) -> MetaSummary {
    MetaSummary {
        id: ep.series_id.clone(),
        media_type: "series".to_string(),
        name: ep.series_title.clone(),
        poster: ep.poster.clone(),
        background: ep.background.clone(),
        logo: None,
        description: ep.overview.clone(),
        release_info: Some(ep.air_date.year().to_string()),
        imdb_rating: None,
        genres: Vec::new(),
        runtime: None,
    }
}

/// Borderless 16:9 widescreen calendar episode card (matching `detail.rs` still craft):
/// - Full-bleed 16:9 still with bottom feather scrim, `S2 E4` bottom-left, crisp countdown bottom-right
/// - Top-right frosted `Oynat` micro-button (`stop_propagation()` -> `play_calendar_episode`)
/// - Muted top-left `İzlendi` tag when `ep.is_watched`
/// - Zero card border/box below still: hover-underlined show title, episode title, 2-line TR overview
fn render_calendar_episode_card(
    app: &AetherApp,
    ep: &CalendarEpisodeItem,
    still_h: Pixels,
    scope: &'static str,
    idx: usize,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let ep_tag = ep.episode_tag();
    let countdown = ep.countdown_tr.clone();
    let is_today = ep.days_delta == 0;
    let is_future = ep.days_delta > 0;
    let is_watched = ep.is_watched;

    let series_title = decode_html_entities(ep.series_title.trim());
    let ep_title = decode_html_entities(ep.ep_title.trim());
    let ep_heading = if ep_title.is_empty() {
        format!("{}. Bölüm", ep.episode)
    } else {
        ep_title
    };

    let ep_overview = ep
        .overview
        .as_deref()
        .map(sanitize_synopsis_source)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_words(&decode_html_entities(&app.display_text_tr(&s)), 120));

    let still_radius = t.card_radius();
    let fallback_bg = t.bg_elevated;
    let series_backdrop = ep
        .background
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| metahub_background_url(&ep.series_id))
        .or_else(|| {
            ep.poster
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
        });
    let poster_fallback = ep
        .poster
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .filter(|p| series_backdrop.as_deref() != Some(p.as_str()));

    let backdrop_layer: AnyElement = if let Some(ref bg_url) = series_backdrop {
        let pf = poster_fallback.clone();
        img(bg_url.clone())
            .size_full()
            .rounded(still_radius)
            .object_fit(ObjectFit::Cover)
            .with_loading(move || render_still_slate_fallback(fallback_bg, still_radius))
            .with_fallback(move || {
                if let Some(poster_url) = pf.clone() {
                    img(poster_url)
                        .size_full()
                        .rounded(still_radius)
                        .object_fit(ObjectFit::Cover)
                        .with_loading(move || {
                            render_still_slate_fallback(fallback_bg, still_radius)
                        })
                        .with_fallback(move || {
                            render_still_slate_fallback(fallback_bg, still_radius)
                        })
                        .into_any_element()
                } else {
                    render_still_slate_fallback(fallback_bg, still_radius)
                }
            })
            .into_any_element()
    } else {
        render_still_slate_fallback(fallback_bg, still_radius)
    };

    // For unaired episodes (`days_delta > 0`), render `series_backdrop` directly to avoid 404 stills.
    // For aired episodes, layer `ep.thumbnail` above `series_backdrop` so any 404 falls back seamlessly.
    let aired_thumb_layer: Option<AnyElement> = if !is_future {
        ep.thumbnail
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .filter(|thumb| series_backdrop.as_deref() != Some(*thumb))
            .map(|thumb| {
                img(thumb.to_string())
                    .size_full()
                    .rounded(still_radius)
                    .object_fit(ObjectFit::Cover)
                    .with_loading(|| div().size_full().into_any_element())
                    .with_fallback(|| div().size_full().into_any_element())
                    .into_any_element()
            })
    } else {
        None
    };

    let ep_summary_still = calendar_episode_to_summary(ep);
    let ep_summary_title = ep_summary_still.clone();
    let ep_summary_heading = ep_summary_still.clone();
    let ep_season = ep.season;
    let ep_number = ep.episode;
    let ep_id_still = (!ep.ep_id.trim().is_empty()).then(|| ep.ep_id.clone());
    let ep_id_title = ep_id_still.clone();
    let ep_id_heading = ep_id_still.clone();
    let ep_for_play = ep.clone();
    let play_btn_id = SharedString::from(format!(
        "cal-play-{scope}-{idx}-{}-s{}e{}",
        ep.series_id, ep.season, ep.episode
    ));

    let hover_border = rgba(0xffffff42);
    let text_primary = t.text_primary;

    div()
        .id(SharedString::from(format!(
            "cal-card-{scope}-{idx}-{}-s{}e{}",
            ep.series_id, ep.season, ep.episode
        )))
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        // 16:9 Widescreen Episode Still
        .child(
            div()
                .id(SharedString::from(format!(
                    "cal-still-{scope}-{idx}-{}-s{}e{}",
                    ep.series_id, ep.season, ep.episode
                )))
                .relative()
                .w_full()
                .h(still_h)
                .rounded(still_radius)
                .bg(t.bg_elevated)
                .border_1()
                .border_color(rgba(0xffffff0e))
                .overflow_hidden()
                .cursor_pointer()
                .hover(move |s| s.border_color(hover_border))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_calendar_episode(
                        &ep_summary_still,
                        ep_season,
                        ep_number,
                        ep_id_still.clone(),
                        cx,
                    );
                }))
                .child(div().absolute().inset_0().child(backdrop_layer))
                .when_some(aired_thumb_layer, |still, thumb| {
                    still.child(div().absolute().inset_0().child(thumb))
                })
                // Bottom feather scrim for episode tag & countdown legibility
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
                            linear_color_stop(rgba(0x000000c4), 1.0),
                        )),
                )
                // Quiet muted top-left "İzlendi" tag when watched
                .when(is_watched, |still| {
                    still.child(
                        div()
                            .absolute()
                            .top(t.s(8.0))
                            .left(t.s(8.0))
                            .h(t.s(24.0))
                            .px(t.s(8.5))
                            .rounded(t.pill_radius())
                            .bg(rgba(0x09090cb0))
                            .border_1()
                            .border_color(rgba(0xffffff1a))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .child(icon_check(t.s(10.0), rgba(0xf5f5f7cc)))
                            .child(
                                div()
                                    .text_size(t.s(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgba(0xf5f5f7cc))
                                    .child("İzlendi"),
                            ),
                    )
                })
                // Top-right frosted "Oynat" micro-button (hidden on unaired future episodes)
                .when(!is_future, |still| {
                    still.child(
                        div()
                            .id(play_btn_id)
                            .absolute()
                            .top(t.s(8.0))
                            .right(t.s(8.0))
                            .h(t.s(26.0))
                            .px(t.s(10.0))
                            .rounded(t.pill_radius())
                            .bg(rgba(0x09090cc2))
                            .border_1()
                            .border_color(rgba(0xffffff28))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap(px(5.0))
                            .text_size(t.s(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(0xf5f5f7))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgba(0x161822eb)).border_color(rgba(0xffffff52)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|_, _, _, cx| {
                                    cx.stop_propagation();
                                }),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.play_calendar_episode(&ep_for_play, cx);
                            }))
                            .child(icon_play_solid(t.s(9.5), rgb(0xf5f5f7)))
                            .child("Oynat"),
                    )
                })
                // Bottom-left S# E# + Bottom-right countdown label
                .child(
                    div()
                        .absolute()
                        .left(t.s(12.0))
                        .right(t.s(12.0))
                        .bottom(t.s(9.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(t.s(8.0))
                        .child(
                            div()
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgba(0xf5f5f7eb))
                                .child(ep_tag),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .when(is_today && !is_watched, |row| {
                                    row.child(
                                        div()
                                            .w(px(5.0))
                                            .h(px(5.0))
                                            .rounded_full()
                                            .bg(t.accent),
                                    )
                                })
                                .child(
                                    div()
                                        .text_size(t.s(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(if is_watched {
                                            rgba(0xf5f5f7a8)
                                        } else if is_today {
                                            rgb(0xf5f5f7)
                                        } else {
                                            rgba(0xf5f5f7dc)
                                        })
                                        .child(countdown),
                                ),
                        ),
                ),
        )
        // Editorial Text Below Still (ZERO card box or border)
        .child(
            div()
                .pt(t.s(10.0))
                .flex()
                .flex_col()
                .gap(px(3.5))
                // Show title (muted hover-underline -> deep-links directly into this episode's Detail view)
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "cal-show-{scope}-{idx}-{}-s{}e{}",
                            ep.series_id, ep.season, ep.episode
                        )))
                        .w_full()
                        .text_size(t.s(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_secondary)
                        .truncate()
                        .cursor_pointer()
                        .hover(move |s| s.text_color(text_primary).underline())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_calendar_episode(
                                &ep_summary_title,
                                ep_season,
                                ep_number,
                                ep_id_title.clone(),
                                cx,
                            );
                        }))
                        .child(series_title),
                )
                // Episode title (clickable deep-link directly to this exact (season, episode))
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "cal-ep-{scope}-{idx}-{}-s{}e{}",
                            ep.series_id, ep.season, ep.episode
                        )))
                        .w_full()
                        .text_size(t.s(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if is_watched {
                            t.text_secondary
                        } else {
                            t.text_primary
                        })
                        .truncate()
                        .cursor_pointer()
                        .hover(move |s| s.text_color(text_primary))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_calendar_episode(
                                &ep_summary_heading,
                                ep_season,
                                ep_number,
                                ep_id_heading.clone(),
                                cx,
                            );
                        }))
                        .child(ep_heading),
                )
                // 2-line Turkish overview
                .when_some(ep_overview, |col, ov| {
                    col.child(
                        div()
                            .w_full()
                            .text_size(t.s(12.0))
                            .line_height(t.s(17.5))
                            .text_color(t.text_secondary)
                            .line_clamp(2)
                            .text_ellipsis()
                            .child(ov),
                    )
                }),
        )
        .into_any_element()
}

fn render_still_slate_fallback(fallback_bg: gpui::Rgba, radius: Pixels) -> AnyElement {
    div()
        .size_full()
        .rounded(radius)
        .bg(fallback_bg)
        .child(
            div()
                .size_full()
                .rounded(radius)
                .bg(linear_gradient(
                    135.0,
                    linear_color_stop(rgba(0xffffff0a), 0.0),
                    linear_color_stop(rgba(0x0000001c), 1.0),
                )),
        )
        .into_any_element()
}

fn render_calendar_skeleton(cols: usize, still_h: Pixels, t: &ThemeTokens) -> AnyElement {
    let row_gap = t.s(20.0);
    let mut rows: Vec<AnyElement> = Vec::new();

    for _ in 0..2 {
        let mut row = div()
            .w_full()
            .flex()
            .flex_row()
            .items_start()
            .gap(row_gap);
        for _ in 0..cols {
            row = row.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(t.s(10.0))
                    .child(
                        div()
                            .w_full()
                            .h(still_h)
                            .rounded(t.card_radius())
                            .bg(t.bg_elevated),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .w(gpui::relative(0.42))
                                    .h(t.s(11.0))
                                    .rounded(px(4.0))
                                    .bg(t.bg_elevated),
                            )
                            .child(
                                div()
                                    .w(gpui::relative(0.76))
                                    .h(t.s(13.0))
                                    .rounded(px(4.0))
                                    .bg(t.bg_surface),
                            )
                            .child(
                                div()
                                    .w(gpui::relative(0.92))
                                    .h(t.s(11.0))
                                    .rounded(px(4.0))
                                    .bg(t.bg_elevated),
                            ),
                    ),
            );
        }
        rows.push(row.into_any_element());
    }

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(t.s(24.0))
        // Quiet 7-day strip skeleton
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(8.0))
                .children((0..7).map(|_| {
                    div()
                        .w(t.s(82.0))
                        .h(t.s(60.0))
                        .rounded(px(10.0))
                        .bg(t.bg_elevated)
                })),
        )
        // Section title bar skeleton
        .child(
            div()
                .w(t.s(220.0))
                .h(t.s(18.0))
                .rounded(px(5.0))
                .bg(t.bg_surface),
        )
        // Responsive 16:9 skeleton rows
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(t.s(24.0))
                .children(rows),
        )
        .into_any_element()
}

fn render_calendar_zero_tracked_empty(
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let cta_hover = t.cta_bg_hover;

    div()
        .w_full()
        .py(t.s(88.0))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(t.s(14.0))
        .child(
            div()
                .w(t.s(50.0))
                .h(t.s(50.0))
                .rounded_full()
                .bg(t.bg_control)
                .border_1()
                .border_color(t.border_hairline)
                .flex()
                .items_center()
                .justify_center()
                .child(icon_nav_calendar(t.text_secondary, t.s(22.0))),
        )
        .child(
            div()
                .max_w(t.s(460.0))
                .text_center()
                .text_size(t.s(17.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.text_primary)
                .child("Takip edilen dizilerin yayın takvimi burada görünür"),
        )
        .child(
            div()
                .max_w(t.s(440.0))
                .text_center()
                .text_size(t.s(13.0))
                .line_height(t.s(20.0))
                .text_color(t.text_secondary)
                .child("Kütüphanene eklediğin veya izlediğin dizilerin yeni ve yaklaşan bölümleri otomatik olarak listelenir."),
        )
        .child(
            div()
                .id("calendar-discover-series-cta")
                .mt(t.s(6.0))
                .h(t.s(40.0))
                .px(t.s(22.0))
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
                    this.open_discover_preset(
                        "series".to_string(),
                        "top".to_string(),
                        String::new(),
                        None,
                        DiscoverYearRange::All,
                        DiscoverSort::Recommended,
                        None,
                        cx,
                    );
                }))
                .child("Popüler Dizilere Göz At"),
        )
        .into_any_element()
}

fn render_selected_day_empty(
    hidden_by_watched_filter: bool,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let hover_bg = t.bg_control_hover;
    let hover_border = t.border_strong;

    div()
        .w_full()
        .py(t.s(48.0))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(t.s(10.0))
        .child(
            div()
                .text_size(t.s(14.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text_primary)
                .child(if hidden_by_watched_filter {
                    "Bu günkü tüm bölümler izlendi"
                } else {
                    "Seçilen günde yayınlanan bölüm yok"
                }),
        )
        .child(
            div()
                .text_size(t.s(12.5))
                .text_color(t.text_muted)
                .child(if hidden_by_watched_filter {
                    "İzlenen bölümleri görmek için filtreyi kapatabilirsin."
                } else {
                    "Başka bir gün seçebilir veya tüm günlere dönebilirsin."
                }),
        )
        .when(hidden_by_watched_filter, |el| {
            el.child(
                div()
                    .id("calendar-day-show-watched")
                    .mt(t.s(4.0))
                    .h(t.s(32.0))
                    .px(t.s(14.0))
                    .rounded(px(8.0))
                    .bg(t.bg_control)
                    .border_1()
                    .border_color(t.border_hairline)
                    .flex()
                    .items_center()
                    .text_size(t.s(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.text_primary)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_calendar_hide_watched(cx);
                    }))
                    .child("İzlenenleri Göster"),
            )
        })
        .into_any_element()
}

fn render_all_watched_empty(t: &ThemeTokens, cx: &mut Context<AetherApp>) -> AnyElement {
    let hover_bg = t.bg_control_hover;
    let hover_border = t.border_strong;

    div()
        .w_full()
        .py(t.s(64.0))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(t.s(10.0))
        .child(
            div()
                .text_size(t.s(16.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.text_primary)
                .child("Tüm yakın dönem bölümleri izlendi"),
        )
        .child(
            div()
                .text_size(t.s(13.0))
                .text_color(t.text_secondary)
                .child("İzlediklerini tekrar görmek için İzlenenleri Gizle filtresini kapatabilirsin."),
        )
        .child(
            div()
                .id("calendar-show-watched-btn")
                .mt(t.s(6.0))
                .h(t.s(34.0))
                .px(t.s(16.0))
                .rounded(px(8.0))
                .bg(t.bg_control)
                .border_1()
                .border_color(t.border_hairline)
                .flex()
                .items_center()
                .text_size(t.s(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text_primary)
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_calendar_hide_watched(cx);
                }))
                .child("İzlenenleri Göster"),
        )
        .into_any_element()
}

fn render_no_upcoming_episodes_empty(
    tracked_series_count: usize,
    far_future_count: usize,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let cta_hover = t.cta_bg_hover;
    let subline = if far_future_count > 0 {
        format!(
            "{tracked_series_count} dizi takip ediliyor · +{far_future_count} bölüm 60 günden daha ileride planlandı."
        )
    } else {
        format!(
            "{tracked_series_count} dizi takip ediliyor. Son 30 gün ve önümüzdeki 60 gün içinde yeni bölüm bulunamadı."
        )
    };

    div()
        .w_full()
        .py(t.s(68.0))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(t.s(12.0))
        .child(
            div()
                .text_size(t.s(16.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.text_primary)
                .child("Yakın tarihli bölüm bulunamadı"),
        )
        .child(
            div()
                .max_w(t.s(460.0))
                .text_center()
                .text_size(t.s(13.0))
                .line_height(t.s(20.0))
                .text_color(t.text_secondary)
                .child(subline),
        )
        .child(
            div()
                .id("calendar-empty-discover-cta")
                .mt(t.s(6.0))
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
                    this.open_discover_preset(
                        "series".to_string(),
                        "top".to_string(),
                        String::new(),
                        None,
                        DiscoverYearRange::All,
                        DiscoverSort::Recommended,
                        None,
                        cx,
                    );
                }))
                .child("Popüler Dizilere Göz At"),
        )
        .into_any_element()
}
