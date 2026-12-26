use gpui::{div, prelude::*, px, rgba, AnyElement, Context, FontWeight, SharedString};

use crate::app::{ActiveInput, AetherApp, Route};
use crate::core::config::{ThemeId, UiScale};
use crate::ui::theme::ThemeTokens;
use crate::ui::{
    icon_chevron, icon_nav_addons, icon_nav_calendar, icon_nav_discover, icon_nav_home,
    icon_nav_library, icon_nav_settings, icon_search_glass,
};

#[derive(Clone, Copy)]
enum NavIcon {
    Home,
    Discover,
    Search,
    Calendar,
    Library,
    Addons,
    Settings,
}

fn render_nav_icon(kind: NavIcon, t: &ThemeTokens, color: gpui::Rgba) -> AnyElement {
    let sz = t.s(14.5);
    match kind {
        NavIcon::Home => icon_nav_home(sz, color),
        NavIcon::Discover => icon_nav_discover(sz, color),
        NavIcon::Search => icon_search_glass(sz, color),
        NavIcon::Calendar => icon_nav_calendar(color, t.s(15.0)),
        NavIcon::Library => icon_nav_library(sz, color),
        NavIcon::Addons => icon_nav_addons(sz, color),
        NavIcon::Settings => icon_nav_settings(sz, color),
    }
}

/// Renders the calm, minimalist 204px Apple TV+ x Linear left navigation sidebar.
pub fn render_sidebar(app: &AetherApp, t: &ThemeTokens, cx: &mut Context<AetherApp>) -> AnyElement {
    let sidebar_w = t.s(204.0);
    let counts = app.library_counts();
    let calendar_unwatched = app.calendar_unwatched_recent_count();
    let is_home = matches!(app.route, Route::Home);
    let is_discover = matches!(app.route, Route::Discover);
    let is_search = matches!(app.route, Route::Search);
    let is_calendar = matches!(app.route, Route::Calendar);
    let is_library = matches!(app.route, Route::Library);
    let is_addons = matches!(app.route, Route::Addons);
    let is_settings = matches!(app.route, Route::Settings);

    let nav_items: [(&str, &str, NavIcon, Route, bool, Option<usize>); 7] = [
        ("nav-home", "Ana Sayfa", NavIcon::Home, Route::Home, is_home, None),
        (
            "nav-discover",
            "Keşfet",
            NavIcon::Discover,
            Route::Discover,
            is_discover,
            None,
        ),
        (
            "nav-search",
            "Arama",
            NavIcon::Search,
            Route::Search,
            is_search,
            None,
        ),
        (
            "nav-calendar",
            "Takvim",
            NavIcon::Calendar,
            Route::Calendar,
            is_calendar,
            if calendar_unwatched > 0 {
                Some(calendar_unwatched)
            } else {
                None
            },
        ),
        (
            "nav-library",
            "Kütüphane",
            NavIcon::Library,
            Route::Library,
            is_library,
            if counts.all > 0 { Some(counts.all) } else { None },
        ),
        (
            "nav-addons",
            "Eklentiler",
            NavIcon::Addons,
            Route::Addons,
            is_addons,
            Some(app.session.addons.len()),
        ),
        (
            "nav-settings",
            "Ayarlar",
            NavIcon::Settings,
            Route::Settings,
            is_settings,
            None,
        ),
    ];

    let mpv_active = app.mpv_state.active_url.is_some()
        || app.mpv_state.window_open
        || app.has_active_player_video();
    let server_online = app.server_health.as_ref().map(|h| h.online).unwrap_or(false);
    let is_auth = app.session.is_authenticated();

    div()
        .w(sidebar_w)
        .h_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .justify_between()
        .bg(t.bg_sidebar)
        .border_r_1()
        .border_color(t.border_hairline)
        .px(t.s(12.0))
        .py(t.s(16.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(t.s(20.0))
                // Crisp native visual brand lockup
                .child(
                    div()
                        .id("brand-home-trigger")
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(10.0))
                        .px(t.s(8.0))
                        .py(t.s(2.0))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.navigate(Route::Home, cx);
                        }))
                        .child(if let Some(logo) = app.brand_logo.clone() {
                            gpui::img(logo)
                                .w(t.s(28.0))
                                .h(t.s(28.0))
                                .rounded(px(7.0))
                                .flex_shrink_0()
                                .object_fit(gpui::ObjectFit::Contain)
                                .into_any_element()
                        } else {
                            div()
                                .w(t.s(28.0))
                                .h(t.s(28.0))
                                .rounded(px(7.0))
                                .flex_shrink_0()
                                .bg(t.cta_bg)
                                .text_color(t.cta_text)
                                .flex()
                                .items_center()
                                .justify_center()
                                .font_weight(FontWeight::BOLD)
                                .text_size(t.s(13.0))
                                .child("A")
                                .into_any_element()
                        })
                        .child(
                            div()
                                .text_size(t.s(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_primary)
                                .truncate()
                                .child("AetherPlayer"),
                        ),
                )
                // Clean monochrome primary navigation
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .children(nav_items.into_iter().map(
                            |(id, label, icon_kind, route, active, badge_count)| {
                                let bg = if active {
                                    rgba(0xffffff0e)
                                } else {
                                    rgba(0x00000000)
                                };
                                let fg = if active {
                                    t.text_primary
                                } else {
                                    t.text_secondary
                                };
                                let icon_color = if active {
                                    t.text_primary
                                } else {
                                    t.text_muted
                                };
                                let hover_bg = t.bg_control;

                                div()
                                    .id(SharedString::from(id))
                                    .w_full()
                                    .h(t.s(34.0))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .px(t.s(10.0))
                                    .rounded(px(7.0))
                                    .bg(bg)
                                    .text_color(fg)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if matches!(route, Route::Search) {
                                            this.open_search_route(Some(window), cx);
                                        } else {
                                            this.navigate(route.clone(), cx);
                                        }
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(t.s(10.0))
                                            .child(render_nav_icon(icon_kind, t, icon_color))
                                            .child(
                                                div()
                                                    .text_size(t.s(13.0))
                                                    .font_weight(if active {
                                                        FontWeight::SEMIBOLD
                                                    } else {
                                                        FontWeight::MEDIUM
                                                    })
                                                    .child(label),
                                            ),
                                    )
                                    .when_some(badge_count, |el, count| {
                                        el.child(
                                            div()
                                                .text_size(t.s(11.0))
                                                .text_color(t.text_muted)
                                                .child(count.to_string()),
                                        )
                                    })
                            },
                        )),
                )
                // Quiet Library Collections shortcut list
                .when(!app.library.collections.is_empty(), |el| {
                    el.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .pt(t.s(10.0))
                            .border_t_1()
                            .border_color(t.border_hairline)
                            .child(
                                div()
                                    .px(t.s(10.0))
                                    .pb(px(4.0))
                                    .text_size(t.s(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_muted)
                                    .child("KOLEKSİYONLAR"),
                            )
                            .children(app.library.collections.iter().take(4).map(|col| {
                                let col_id = col.id.clone();
                                let col_name = col.name.clone();
                                let active = is_library
                                    && app.library_filter.collection_id.as_deref()
                                        == Some(col.id.as_str());
                                let hover_bg = t.bg_control;
                                div()
                                    .id(SharedString::from(format!("sb-col-{}", col.id)))
                                    .h(t.s(30.0))
                                    .px(t.s(10.0))
                                    .rounded(px(7.0))
                                    .bg(if active {
                                        rgba(0xffffff0e)
                                    } else {
                                        rgba(0x00000000)
                                    })
                                    .flex()
                                    .items_center()
                                    .text_size(t.s(12.0))
                                    .text_color(if active {
                                        t.text_primary
                                    } else {
                                        t.text_secondary
                                    })
                                    .truncate()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.library_filter.collection_id = Some(col_id.clone());
                                        this.library_filter.tab =
                                            crate::core::library::LibraryFilterTab::All;
                                        this.navigate(Route::Library, cx);
                                    }))
                                    .child(col_name)
                            })),
                    )
                }),
        )
        // Minimal bottom status rows (Player + Stremio Account)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .pt(t.s(10.0))
                .border_t_1()
                .border_color(t.border_hairline)
                .child({
                    let hover_bg = t.bg_control;
                    let hover_card_bg = t.bg_control_hover;
                    let hover_border = t.border_subtle;
                    let bg_now_playing = if mpv_active && !matches!(app.route, Route::Player) {
                        app.now_playing_meta.as_ref()
                    } else {
                        None
                    };

                    if let Some(meta) = bg_now_playing {
                        let title = if meta.name.trim().is_empty() {
                            "Oynatıcıya Dön".to_string()
                        } else {
                            meta.name.clone()
                        };
                        let ep_tag = app
                            .now_playing_episode
                            .as_ref()
                            .map(|ep| format!("S{} E{}", ep.season, ep.episode));
                        let progress = (app.mpv_state.progress_ratio() as f32).clamp(0.0, 1.0);
                        let dot_color = if app.mpv_state.paused {
                            t.text_muted
                        } else {
                            t.accent
                        };

                        div()
                            .id("sidebar-player-studio-btn")
                            .w_full()
                            .rounded(px(8.0))
                            .overflow_hidden()
                            .bg(t.bg_control)
                            .border_1()
                            .border_color(t.border_hairline)
                            .flex()
                            .flex_col()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_card_bg).border_color(hover_border))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.enter_player_route(Some(window), cx);
                            }))
                            .child(
                                div()
                                    .px(t.s(10.0))
                                    .pt(t.s(8.0))
                                    .pb(t.s(7.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(6.0))
                                            .child(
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
                                                            .flex_shrink_0()
                                                            .bg(dot_color),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(t.s(10.5))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(t.text_muted)
                                                            .child("Oynatıcıya Dön"),
                                                    ),
                                            )
                                            .when_some(ep_tag, |el, tag| {
                                                el.child(
                                                    div()
                                                        .px(px(5.0))
                                                        .py(px(1.0))
                                                        .rounded(px(4.0))
                                                        .bg(rgba(0xffffff0c))
                                                        .flex_shrink_0()
                                                        .text_size(t.s(10.0))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(t.text_secondary)
                                                        .child(tag),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_size(t.s(12.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.text_primary)
                                                    .truncate()
                                                    .child(title),
                                            )
                                            .child(icon_chevron(t.s(11.0), t.text_muted, true)),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .h(px(2.0))
                                    .bg(rgba(0xffffff14))
                                    .child(
                                        div()
                                            .h_full()
                                            .w(gpui::relative(progress))
                                            .bg(t.accent),
                                    ),
                            )
                            .into_any_element()
                    } else {
                        let dot_color = if mpv_active {
                            t.accent
                        } else if app.libmpv_available {
                            t.status_ok
                        } else {
                            t.text_muted
                        };
                        div()
                            .id("sidebar-player-studio-btn")
                            .h(t.s(34.0))
                            .px(t.s(10.0))
                            .rounded(px(7.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if this.mpv_state.active_url.is_some()
                                    || this.mpv_state.window_open
                                    || this.has_active_player_video()
                                {
                                    this.enter_player_route(Some(window), cx);
                                } else {
                                    this.player_bar_expanded = !this.player_bar_expanded;
                                    cx.notify();
                                }
                            }))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(t.s(8.0))
                                    .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(dot_color))
                                    .child(
                                        div()
                                            .text_size(t.s(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.text_secondary)
                                            .child(if mpv_active {
                                                "Oynatıcıya Dön"
                                            } else {
                                                "Oynatıcı"
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(t.s(10.5))
                                    .text_color(t.text_muted)
                                    .child(if mpv_active {
                                        "Aktif"
                                    } else if app.player_bar_expanded {
                                        "Gizle"
                                    } else {
                                        "Hazır"
                                    }),
                            )
                            .into_any_element()
                    }
                })
                .child({
                    let hover_bg = t.bg_control;
                    div()
                        .id("sidebar-account-card")
                        .px(t.s(10.0))
                        .py(t.s(8.0))
                        .rounded(px(7.0))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.navigate(Route::Library, cx);
                        }))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(t.s(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_primary)
                                        .truncate()
                                        .child(if is_auth {
                                            app.session.display_username()
                                        } else {
                                            "Stremio Bağla".to_string()
                                        }),
                                )
                                .child(
                                    div()
                                        .w(px(6.0))
                                        .h(px(6.0))
                                        .rounded_full()
                                        .bg(if is_auth { t.status_ok } else { t.text_muted }),
                                ),
                        )
                        .child(
                            div()
                                .text_size(t.s(10.5))
                                .text_color(t.text_muted)
                                .truncate()
                                .child(if is_auth {
                                    format!(
                                        "{} öğe · {}",
                                        counts.stremio_library,
                                        if server_online {
                                            "Sunucu 11470"
                                        } else if app.server_starting {
                                            "Başlatılıyor..."
                                        } else {
                                            "Bulut"
                                        }
                                    )
                                } else {
                                    "Misafir modu".to_string()
                                }),
                        )
                }),
        )
        .into_any_element()
}

/// Renders the ultra-quiet 54px Topbar (borderless-feel search trigger `/`, Ctrl+K, theme/scale).
pub fn render_topbar(app: &AetherApp, t: &ThemeTokens, cx: &mut Context<AetherApp>) -> AnyElement {
    let search_focused = app.active_input == ActiveInput::TopSearch;
    let can_back = app.can_go_back();
    let can_forward = app.can_go_forward();
    let show_history_nav = can_back || can_forward;
    let theme_label = app.config.theme.label_tr();
    let scale_label = app.config.scale.label_tr();

    let search_display = if app.search_query.is_empty() {
        "Film, dizi, konu (örn. post-apokaliptik) veya IMDb ara...".to_string()
    } else if search_focused {
        format!("{}|", app.search_query)
    } else {
        app.search_query.clone()
    };
    let search_box_w = if app.viewport_width_px >= 1800.0 {
        t.s(490.0)
    } else {
        t.s(430.0)
    };

    let hover_control = t.bg_control_hover;
    let text_primary = t.text_primary;

    div()
        .h(t.s(54.0))
        .w_full()
        .flex_shrink_0()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(t.s(14.0))
        .px(t.s(28.0))
        .bg(t.bg_topbar)
        .border_b_1()
        .border_color(t.border_hairline)
        // Left: Quiet Back & Forward History Controls + Search Trigger
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(10.0))
                .flex_1()
                .min_w_0()
                .when(show_history_nav, |el| {
                    let back_btn = if can_back {
                        div()
                            .id("topbar-back-btn")
                            .h(t.s(32.0))
                            .px(t.s(9.0))
                            .rounded(px(7.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(t.s(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_secondary)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_control).text_color(text_primary))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.go_back(cx);
                            }))
                            .child(icon_chevron(t.s(12.0), t.text_secondary, false))
                            .child("Geri")
                            .into_any_element()
                    } else {
                        div()
                            .id("topbar-back-btn")
                            .h(t.s(32.0))
                            .px(t.s(9.0))
                            .rounded(px(7.0))
                            .opacity(0.32)
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(t.s(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_muted)
                            .child(icon_chevron(t.s(12.0), t.text_muted, false))
                            .child("Geri")
                            .into_any_element()
                    };

                    let forward_btn = if can_forward {
                        div()
                            .id("topbar-forward-btn")
                            .w(t.s(30.0))
                            .h(t.s(32.0))
                            .rounded(px(7.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_control))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.go_forward(cx);
                            }))
                            .child(icon_chevron(t.s(12.0), t.text_secondary, true))
                            .into_any_element()
                    } else {
                        div()
                            .id("topbar-forward-btn")
                            .w(t.s(30.0))
                            .h(t.s(32.0))
                            .rounded(px(7.0))
                            .opacity(0.30)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon_chevron(t.s(12.0), t.text_muted, true))
                            .into_any_element()
                    };

                    el.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(2.0))
                            .flex_shrink_0()
                            .child(back_btn)
                            .child(forward_btn),
                    )
                })
                .child(if matches!(app.route, Route::Search) {
                    div()
                        .text_size(t.s(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text_secondary)
                        .child("Arama")
                        .into_any_element()
                } else {
                    div()
                        .id("topbar-search-input")
                        .w(search_box_w)
                        .max_w_full()
                        .h(t.s(34.0))
                        .px(t.s(11.0))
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
                        .justify_between()
                        .gap(t.s(8.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_control))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_search_route(Some(window), cx);
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(8.0))
                                .child(icon_search_glass(t.s(13.0), t.text_muted))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(t.s(12.5))
                                        .text_color(if app.search_query.is_empty() {
                                            t.text_muted
                                        } else {
                                            t.text_primary
                                        })
                                        .child(search_display),
                                ),
                        )
                        .child(if !app.search_query.is_empty() {
                            div()
                                .id("topbar-search-clear")
                                .text_size(t.s(11.0))
                                .text_color(t.text_muted)
                                .cursor_pointer()
                                .hover(move |s| s.text_color(text_primary))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.clear_search(cx);
                                }))
                                .child("Temizle")
                                .into_any_element()
                        } else {
                            div()
                                .px(px(5.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(rgba(0xffffff0c))
                                .text_size(t.s(10.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_muted)
                                .child("/")
                                .into_any_element()
                        })
                        .into_any_element()
                }),
        )
        // Right: Compact quiet Ctrl+K, Theme & Scale triggers (NO oval pills!)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(6.0))
                .flex_shrink_0()
                .child(
                    div()
                        .id("topbar-cmd-palette-btn")
                        .h(t.s(32.0))
                        .px(t.s(10.0))
                        .rounded(px(7.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_control))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_palette(window, cx);
                        }))
                        .child(
                            div()
                                .text_size(t.s(12.0))
                                .text_color(t.text_secondary)
                                .child("Komut"),
                        )
                        .child(
                            div()
                                .px(px(5.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(rgba(0xffffff0c))
                                .text_size(t.s(10.0))
                                .text_color(t.text_muted)
                                .child("Ctrl+K"),
                        ),
                )
                .child(
                    div()
                        .id("topbar-theme-cycle")
                        .h(t.s(32.0))
                        .px(t.s(10.0))
                        .rounded(px(7.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_control))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cycle_theme(cx);
                        }))
                        .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(t.accent))
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_secondary)
                                .child(theme_label),
                        ),
                )
                .child(
                    div()
                        .id("topbar-scale-cycle")
                        .h(t.s(32.0))
                        .px(t.s(9.0))
                        .rounded(px(7.0))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_control))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cycle_scale(cx);
                        }))
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .text_color(t.text_muted)
                                .child(scale_label),
                        ),
                ),
        )
        .into_any_element()
}

/// Renders the quiet bottom-center Apple OSD toast notification when present.
pub fn render_toast(app: &AetherApp, t: &ThemeTokens) -> Option<AnyElement> {
    let msg = app.toast_message.as_ref()?;
    let dot_color = if app.toast_is_error {
        t.status_err
    } else {
        t.status_ok
    };

    Some(
        div()
            .absolute()
            .bottom(t.s(26.0))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .px(t.s(16.0))
                    .py(t.s(10.0))
                    .rounded(t.pill_radius())
                    .bg(t.bg_glass)
                    .border_1()
                    .border_color(t.border_strong)
                    .shadow(t.modal_shadow())
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(t.s(9.0))
                    .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(dot_color))
                    .child(
                        div()
                            .text_size(t.s(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_primary)
                            .child(msg.clone()),
                    ),
            )
            .into_any_element(),
    )
}

/// Helper to return the next ThemeId in live-switch order.
pub fn next_theme(current: ThemeId) -> ThemeId {
    let all = ThemeId::ALL;
    let idx = all.iter().position(|&x| x == current).unwrap_or(0);
    all[(idx + 1) % all.len()]
}

/// Helper to return the next UiScale in live-switch order.
pub fn next_scale(current: UiScale) -> UiScale {
    let all = UiScale::ALL;
    let idx = all.iter().position(|&x| x == current).unwrap_or(1);
    all[(idx + 1) % all.len()]
}
