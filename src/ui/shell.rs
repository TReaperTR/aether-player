use gpui::{
    div, prelude::*, px, rgba, AnyElement, Context, FontWeight, MouseButton, SharedString,
};

use crate::app::{ActiveInput, AetherApp, FirstRunBootstrapState, Route, SettingsTab};
use crate::core::config::{ThemeId, UiScale};
use crate::core::updater::{
    ReleaseInfo, StagedUpdate, UpdateCheckOutcome, UpdateProgress, APP_VERSION,
    GITHUB_RELEASES_URL,
};
use crate::ui::theme::ThemeTokens;
use crate::ui::{
    icon_chevron, icon_close, icon_nav_addons, icon_nav_calendar, icon_nav_discover,
    icon_nav_downloads, icon_nav_home, icon_nav_library, icon_nav_settings, icon_search_glass,
};

#[derive(Clone, Copy)]
enum NavIcon {
    Home,
    Discover,
    Search,
    Calendar,
    Library,
    Downloads,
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
        NavIcon::Downloads => icon_nav_downloads(sz, color),
        NavIcon::Addons => icon_nav_addons(sz, color),
        NavIcon::Settings => icon_nav_settings(sz, color),
    }
}

fn render_sidebar_section_label(label: &'static str, t: &ThemeTokens) -> AnyElement {
    div()
        .px(t.s(10.0))
        .pb(px(3.0))
        .text_size(t.s(9.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.text_muted)
        .child(label)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_sidebar_nav_row(
    id: &'static str,
    label: &'static str,
    icon_kind: NavIcon,
    route: Route,
    active: bool,
    badge: Option<(String, bool)>,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let bg = if active {
        rgba(0xffffff0d)
    } else {
        rgba(0x00000000)
    };
    let fg = if active {
        t.text_primary
    } else {
        t.text_secondary
    };
    let icon_color = if active { t.text_primary } else { t.text_muted };
    let hover_bg = t.bg_control;

    div()
        .id(SharedString::from(id))
        .relative()
        .w_full()
        .h(t.s(33.0))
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
                if matches!(route, Route::Library) {
                    this.library_filter.collection_id = None;
                }
                this.navigate(route.clone(), cx);
            }
        }))
        // Crisp 2.5px x 16px Linear/Seanime left active accent indicator
        .when(active, |el| {
            el.child(
                div()
                    .absolute()
                    .left(px(0.0))
                    .top(t.s(8.5))
                    .w(px(2.5))
                    .h(t.s(16.0))
                    .rounded_full()
                    .bg(t.accent),
            )
        })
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
        .when_some(badge, |el, (text, is_accent)| {
            el.child(
                div()
                    .text_size(t.s(11.0))
                    .font_weight(if is_accent {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if is_accent { t.accent } else { t.text_muted })
                    .child(text),
            )
        })
        .into_any_element()
}

/// Renders the calm, minimalist 204px Apple TV+ x Linear x Seanime left navigation sidebar.
pub fn render_sidebar(app: &AetherApp, t: &ThemeTokens, cx: &mut Context<AetherApp>) -> AnyElement {
    let sidebar_w = t.s(204.0);
    let counts = app.library_counts();
    let calendar_unwatched = app.calendar_unwatched_recent_count();
    let is_home = matches!(app.route, Route::Home);
    let is_discover = matches!(app.route, Route::Discover);
    let is_search = matches!(app.route, Route::Search);
    let is_calendar = matches!(app.route, Route::Calendar);
    let is_library = matches!(app.route, Route::Library);
    let is_library_root = is_library && app.library_filter.collection_id.is_none();
    let is_downloads = matches!(app.route, Route::Downloads);
    let is_addons = matches!(app.route, Route::Addons);
    let is_settings = matches!(app.route, Route::Settings);

    let browse_items: [(&str, &str, NavIcon, Route, bool, Option<(String, bool)>); 4] = [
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
                Some((calendar_unwatched.to_string(), false))
            } else {
                None
            },
        ),
    ];

    let system_items: [(&str, &str, NavIcon, Route, bool, Option<(String, bool)>); 2] = [
        (
            "nav-addons",
            "Eklentiler",
            NavIcon::Addons,
            Route::Addons,
            is_addons,
            Some((app.session.addons.len().to_string(), false)),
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

    let mpv_active = app.has_active_playback_session() || app.has_active_player_video();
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
                .gap(t.s(16.0))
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
                // Group 1: Gözat (Ana Sayfa, Keşfet, Arama, Takvim)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(render_sidebar_section_label("GÖZAT", t))
                        .children(browse_items.into_iter().map(
                            |(id, label, icon_kind, route, active, badge_count)| {
                                render_sidebar_nav_row(
                                    id,
                                    label,
                                    icon_kind,
                                    route,
                                    active,
                                    badge_count,
                                    t,
                                    cx,
                                )
                            },
                        )),
                )
                // Group 2: Kütüphane + Koleksiyonlar
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .pt(t.s(10.0))
                        .border_t_1()
                        .border_color(t.border_hairline)
                        .child(render_sidebar_section_label("KÜTÜPHANE", t))
                        .child(render_sidebar_nav_row(
                            "nav-library",
                            "Kütüphane",
                            NavIcon::Library,
                            Route::Library,
                            is_library_root,
                            if counts.all > 0 {
                                Some((counts.all.to_string(), false))
                            } else {
                                None
                            },
                            t,
                            cx,
                        ))
                        .child(render_sidebar_nav_row(
                            "nav-downloads",
                            "İndirilenler",
                            NavIcon::Downloads,
                            Route::Downloads,
                            is_downloads,
                            app.active_downloads_badge(),
                            t,
                            cx,
                        ))
                        .when(!app.library.collections.is_empty(), |el| {
                            el.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .pt(t.s(4.0))
                                    .child(render_sidebar_section_label("KOLEKSİYONLAR", t))
                                    .children(app.library.collections.iter().take(4).map(|col| {
                                        let col_id = col.id.clone();
                                        let col_name = col.name.clone();
                                        let active = is_library
                                            && app.library_filter.collection_id.as_deref()
                                                == Some(col.id.as_str());
                                        let hover_bg = t.bg_control;
                                        div()
                                            .id(SharedString::from(format!("sb-col-{}", col.id)))
                                            .relative()
                                            .h(t.s(30.0))
                                            .px(t.s(10.0))
                                            .rounded(px(7.0))
                                            .bg(if active {
                                                rgba(0xffffff0d)
                                            } else {
                                                rgba(0x00000000)
                                            })
                                            .flex()
                                            .items_center()
                                            .text_size(t.s(12.0))
                                            .font_weight(if active {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .text_color(if active {
                                                t.text_primary
                                            } else {
                                                t.text_secondary
                                            })
                                            .truncate()
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(hover_bg))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.library_filter.collection_id =
                                                    Some(col_id.clone());
                                                this.library_filter.tab =
                                                    crate::core::library::LibraryFilterTab::All;
                                                this.navigate(Route::Library, cx);
                                            }))
                                            .when(active, |cel| {
                                                cel.child(
                                                    div()
                                                        .absolute()
                                                        .left(px(0.0))
                                                        .top(t.s(7.0))
                                                        .w(px(2.5))
                                                        .h(t.s(16.0))
                                                        .rounded_full()
                                                        .bg(t.accent),
                                                )
                                            })
                                            .child(col_name)
                                    })),
                            )
                        }),
                )
                // Group 3: Sistem (Eklentiler, Ayarlar)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .pt(t.s(10.0))
                        .border_t_1()
                        .border_color(t.border_hairline)
                        .child(render_sidebar_section_label("SİSTEM", t))
                        .children(system_items.into_iter().map(
                            |(id, label, icon_kind, route, active, badge_count)| {
                                render_sidebar_nav_row(
                                    id,
                                    label,
                                    icon_kind,
                                    route,
                                    active,
                                    badge_count,
                                    t,
                                    cx,
                                )
                            },
                        )),
                ),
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
                        let status_label = if mpv_active {
                            "Aktif"
                        } else if app.libmpv_available {
                            "Hazır"
                        } else {
                            "Kurulum"
                        };
                        div()
                            .id("sidebar-player-studio-btn")
                            .px(t.s(10.0))
                            .py(t.s(8.0))
                            .rounded(px(7.0))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if this.has_active_playback_session()
                                    || this.has_active_player_video()
                                {
                                    this.enter_player_route(Some(window), cx);
                                } else {
                                    this.player_bar_expanded = false;
                                    this.open_settings_tab(SettingsTab::PlaybackGpu, cx);
                                }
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
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(t.s(7.0))
                                            .child(
                                                div()
                                                    .w(px(6.0))
                                                    .h(px(6.0))
                                                    .rounded_full()
                                                    .bg(dot_color),
                                            )
                                            .child(
                                                div()
                                                    .text_size(t.s(12.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(t.text_primary)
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
                                            .child(status_label),
                                    ),
                            )
                            .when(!mpv_active, |card| {
                                card.child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .text_size(t.s(10.5))
                                                .text_color(t.text_muted)
                                                .truncate()
                                                .child("Oynatma ayarları"),
                                        )
                                        .child(icon_chevron(t.s(10.0), t.text_muted, true)),
                                )
                            })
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

/// Renders the ultra-quiet 54px Topbar (reliable IBeam search trigger `/`, calm 30px utility controls).
pub fn render_topbar(app: &AetherApp, t: &ThemeTokens, cx: &mut Context<AetherApp>) -> AnyElement {
    let search_focused = app.active_input == ActiveInput::TopSearch;
    let can_back = app.can_go_back();
    let can_forward = app.can_go_forward();
    let show_history_nav = can_back || can_forward;
    let theme_label = app.config.theme.label_tr();
    let scale_label = app.config.scale.label_tr();
    let trimmed_query = app.search_query.trim();
    let has_search_query = !trimmed_query.is_empty();
    let search_match_count = if has_search_query {
        app.filtered_search_items().len()
    } else {
        0
    };

    let search_display = if app.search_query.is_empty() {
        "Film, dizi, oyuncu veya konu ara...".to_string()
    } else {
        app.search_query.clone()
    };

    let hover_control = t.bg_control_hover;
    let hover_hairline = t.border_hairline;
    let hover_border = t.border_strong;
    let text_primary = t.text_primary;

    let topbar_row = div()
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
        // Left: Quiet Back & Forward History Controls + Search Trigger / Search Status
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
                            .h(t.s(30.0))
                            .px(t.s(9.0))
                            .rounded(px(7.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(t.s(12.0))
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
                            .h(t.s(30.0))
                            .px(t.s(9.0))
                            .rounded(px(7.0))
                            .opacity(0.32)
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(t.s(12.0))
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
                            .h(t.s(30.0))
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
                            .h(t.s(30.0))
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
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(8.0))
                        .child(
                            div()
                                .text_size(t.s(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_primary)
                                .child("Arama Merkezi"),
                        )
                        .child(if has_search_query {
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_size(t.s(12.0))
                                        .text_color(t.text_muted)
                                        .child("·"),
                                )
                                .when(app.search_stage2_loading, |el| {
                                    el.child(
                                        div()
                                            .w(px(5.0))
                                            .h(px(5.0))
                                            .rounded_full()
                                            .bg(t.accent),
                                    )
                                })
                                .child(
                                    div()
                                        .text_size(t.s(12.0))
                                        .text_color(t.text_muted)
                                        .child(
                                            if app.search_loading
                                                && search_match_count == 0
                                                && app.search_people.is_empty()
                                            {
                                                "Aranıyor...".to_string()
                                            } else {
                                                format!("{search_match_count} eşleşme")
                                            },
                                        ),
                                )
                                .into_any_element()
                        } else {
                            div()
                                .px(px(5.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(rgba(0xffffff08))
                                .border_1()
                                .border_color(t.border_hairline)
                                .text_size(t.s(10.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_muted)
                                .child("/")
                                .into_any_element()
                        })
                        .into_any_element()
                } else {
                    div()
                        .id("topbar-search-input")
                        .flex_1()
                        .min_w(px(220.0))
                        .max_w(px(460.0))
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
                        .cursor_text()
                        .hover(move |s| s.bg(hover_control).border_color(hover_border))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_search_route(Some(window), cx);
                            }),
                        )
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
                                .flex_shrink_0()
                                .w(t.s(20.0))
                                .h(t.s(20.0))
                                .rounded_full()
                                .bg(rgba(0xffffff10))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xffffff22)))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.clear_search(cx);
                                    }),
                                )
                                .child(icon_close(t.s(9.5), t.text_secondary))
                                .into_any_element()
                        } else {
                            div()
                                .px(px(5.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(rgba(0xffffff0a))
                                .border_1()
                                .border_color(t.border_hairline)
                                .text_size(t.s(10.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_muted)
                                .child("/")
                                .into_any_element()
                        })
                        .into_any_element()
                }),
        )
        // Right: Quiet monochrome 30px utility controls with hairline hover only
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(6.0))
                .flex_shrink_0()
                .when_some(render_topbar_bootstrap_pill(app, t, cx), |row, pill| {
                    row.child(pill)
                })
                .child(
                    div()
                        .id("topbar-cmd-palette-btn")
                        .h(t.s(30.0))
                        .px(t.s(9.0))
                        .rounded(px(7.0))
                        .border_1()
                        .border_color(rgba(0x00000000))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .text_color(t.text_muted)
                        .cursor_pointer()
                        .hover(move |s| {
                            s.bg(hover_control)
                                .border_color(hover_hairline)
                                .text_color(text_primary)
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_palette(window, cx);
                        }))
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .child("Komut"),
                        )
                        .child(
                            div()
                                .px(px(5.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(rgba(0xffffff08))
                                .border_1()
                                .border_color(t.border_hairline)
                                .text_size(t.s(10.0))
                                .text_color(t.text_muted)
                                .child("Ctrl+K"),
                        ),
                )
                .child(
                    div()
                        .id("topbar-theme-cycle")
                        .h(t.s(30.0))
                        .px(t.s(9.0))
                        .rounded(px(7.0))
                        .border_1()
                        .border_color(rgba(0x00000000))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .text_color(t.text_muted)
                        .cursor_pointer()
                        .hover(move |s| {
                            s.bg(hover_control)
                                .border_color(hover_hairline)
                                .text_color(text_primary)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cycle_theme(cx);
                        }))
                        .child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(t.accent))
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .child(theme_label),
                        ),
                )
                .child(
                    div()
                        .id("topbar-scale-cycle")
                        .h(t.s(30.0))
                        .px(t.s(8.0))
                        .rounded(px(7.0))
                        .border_1()
                        .border_color(rgba(0x00000000))
                        .flex()
                        .items_center()
                        .text_color(t.text_muted)
                        .cursor_pointer()
                        .hover(move |s| {
                            s.bg(hover_control)
                                .border_color(hover_hairline)
                                .text_color(text_primary)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cycle_scale(cx);
                        }))
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .child(scale_label),
                        ),
                ),
        );

    let play_blocking_strip = render_play_blocking_bootstrap_strip(app, t, cx);
    let update_banner = render_update_banner(app, t, cx);

    div()
        .w_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .child(topbar_row)
        .when_some(play_blocking_strip, |col, strip| col.child(strip))
        .when_some(update_banner, |col, banner| col.child(banner))
        .into_any_element()
}

#[derive(Debug, Clone, PartialEq)]
enum TopbarBootstrapPillState {
    Running {
        label: String,
        fill: f32,
    },
    Failed {
        label: &'static str,
    },
}

fn topbar_bootstrap_pill_state(
    route: &Route,
    state: &FirstRunBootstrapState,
) -> Option<TopbarBootstrapPillState> {
    if matches!(route, Route::Player) {
        return None;
    }
    match state {
        FirstRunBootstrapState::Running {
            active, percent, ..
        } => {
            let pct = (*percent).min(100);
            Some(TopbarBootstrapPillState::Running {
                label: format!("Kurulum: {} %{pct}", active.label_tr()),
                fill: (pct as f32 / 100.0).clamp(0.03, 1.0),
            })
        }
        FirstRunBootstrapState::Failed { .. } => Some(TopbarBootstrapPillState::Failed {
            label: "Kurulum eksik",
        }),
        FirstRunBootstrapState::Idle
        | FirstRunBootstrapState::Probing
        | FirstRunBootstrapState::Ready => None,
    }
}

fn render_topbar_bootstrap_pill(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> Option<AnyElement> {
    let pill_state = topbar_bootstrap_pill_state(&app.route, &app.bootstrap_state)?;
    let hover_control = t.bg_control_hover;
    let hover_border = t.border_strong;

    Some(match pill_state {
        TopbarBootstrapPillState::Running { label, fill } => div()
            .id("topbar-bootstrap-pill")
            .relative()
            .h(t.s(28.0))
            .max_w(t.s(250.0))
            .px(t.s(10.0))
            .rounded(t.pill_radius())
            .overflow_hidden()
            .bg(t.bg_glass)
            .border_1()
            .border_color(t.border_subtle)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .hover(move |s| s.bg(hover_control).border_color(hover_border))
            .on_click(cx.listener(|this, _, _, cx| {
                this.open_settings_tab(SettingsTab::BackupSystem, cx);
            }))
            .child(
                div()
                    .flex_shrink_0()
                    .w(px(6.0))
                    .h(px(6.0))
                    .rounded_full()
                    .bg(t.accent),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(t.s(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.text_primary)
                    .child(label),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(2.0))
                    .bg(rgba(0xffffff16))
                    .child(div().h_full().w(gpui::relative(fill)).bg(t.accent)),
            )
            .into_any_element(),
        TopbarBootstrapPillState::Failed { label } => div()
            .id("topbar-bootstrap-pill")
            .h(t.s(28.0))
            .px(t.s(10.0))
            .rounded(t.pill_radius())
            .bg(t.status_warn_bg)
            .border_1()
            .border_color(t.border_subtle)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .hover(move |s| s.border_color(hover_border))
            .on_click(cx.listener(|this, _, _, cx| {
                this.open_settings_tab(SettingsTab::BackupSystem, cx);
            }))
            .child(
                div()
                    .flex_shrink_0()
                    .w(px(6.0))
                    .h(px(6.0))
                    .rounded_full()
                    .bg(t.status_warn),
            )
            .child(
                div()
                    .text_size(t.s(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.status_warn)
                    .child(label),
            )
            .into_any_element(),
    })
}

#[derive(Debug, Clone, PartialEq)]
struct PlayBlockingStripModel {
    text: String,
    fill: f32,
}

fn play_blocking_bootstrap_strip_model(
    route: &Route,
    state: &FirstRunBootstrapState,
) -> Option<PlayBlockingStripModel> {
    if matches!(route, Route::Player) {
        return None;
    }
    match state {
        FirstRunBootstrapState::Running {
            active,
            percent,
            label,
            blocks_playback: true,
            ..
        } => {
            let pct = (*percent).min(100);
            let display_label = if label.trim().is_empty() {
                active.label_tr()
            } else {
                label.trim()
            };
            Some(PlayBlockingStripModel {
                text: format!("{display_label} · %{pct} · Hazır olunca otomatik başlayacak"),
                fill: (pct as f32 / 100.0).clamp(0.04, 1.0),
            })
        }
        _ => None,
    }
}

/// Renders the calm 38px play-blocking auto-bootstrap progress strip directly beneath the topbar
/// whenever the user clicked Play on a PC missing a required playback runtime.
fn render_play_blocking_bootstrap_strip(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> Option<AnyElement> {
    let model = play_blocking_bootstrap_strip_model(&app.route, &app.bootstrap_state)?;
    let hover_control = t.bg_control_hover;
    let hover_border = t.border_strong;

    Some(
        div()
            .id("bootstrap-play-blocking-strip")
            .w_full()
            .min_h(t.s(38.0))
            .px(t.s(28.0))
            .py(t.s(6.0))
            .bg(t.bg_glass)
            .border_b_1()
            .border_color(t.border_subtle)
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(t.s(12.0))
            .child(
                div()
                    .flex_1()
                    .min_w(t.s(220.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(t.s(8.0))
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded_full()
                            .bg(t.accent),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(t.s(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_primary)
                            .child(model.text),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(t.s(10.0))
                    .child(
                        div()
                            .w(t.s(172.0))
                            .h(px(4.0))
                            .rounded_full()
                            .bg(rgba(0xffffff18))
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(model.fill))
                                    .rounded_full()
                                    .bg(t.accent),
                            ),
                    )
                    .child(
                        div()
                            .id("bootstrap-play-blocking-cancel")
                            .h(t.s(26.0))
                            .px(t.s(11.0))
                            .rounded(t.pill_radius())
                            .bg(t.bg_control)
                            .border_1()
                            .border_color(t.border_subtle)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(t.s(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_primary)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_control).border_color(hover_border))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_runtime_bootstrap(cx);
                            }))
                            .child("İptal"),
                    ),
            )
            .into_any_element(),
    )
}

fn format_update_mb_stats(progress: Option<&UpdateProgress>) -> (String, f32, String) {
    let Some(p) = progress else {
        return (
            "Güncelleme hazırlanıyor...".to_string(),
            0.04,
            "Başlatılıyor...".to_string(),
        );
    };
    let phase = p.phase_text();
    let dl = p.downloaded();
    let total = p.total();
    let fill = if total > 0 {
        p.fraction().clamp(0.03, 1.0)
    } else {
        0.18
    };
    let stats = if total > 0 {
        let pct = p.percent();
        let dl_mb = dl as f64 / (1024.0 * 1024.0);
        let total_mb = total as f64 / (1024.0 * 1024.0);
        format!("{pct}% · {dl_mb:.1} / {total_mb:.1} MB")
    } else if dl > 0 {
        let dl_mb = dl as f64 / (1024.0 * 1024.0);
        format!("{dl_mb:.1} MB")
    } else {
        "Başlatılıyor...".to_string()
    };
    (phase, fill, stats)
}

fn strip_forbidden_unicode_symbols(input: &str) -> String {
    input
        .chars()
        .filter(|&ch| {
            let cp = ch as u32;
            !((0x1F000..=0x1FFFF).contains(&cp)
                || (0x2600..=0x27BF).contains(&cp)
                || (0x231A..=0x23FA).contains(&cp)
                || cp == 0xFE0F)
        })
        .collect()
}

fn format_release_notes_preview(body: Option<&str>, max_lines: usize) -> (Vec<String>, bool) {
    let Some(raw) = body.map(str::trim).filter(|s| !s.is_empty()) else {
        return (
            vec!["Bu sürüm için sürüm notu paylaşılmamış.".to_string()],
            false,
        );
    };

    let mut lines: Vec<String> = Vec::new();
    let mut truncated = false;

    for raw_line in raw.lines() {
        let cleaned = strip_forbidden_unicode_symbols(raw_line);
        let trimmed = cleaned.trim();
        if trimmed.is_empty() {
            continue;
        }
        let formatted = if let Some(rest) = trimmed
            .strip_prefix("### ")
            .or_else(|| trimmed.strip_prefix("## "))
            .or_else(|| trimmed.strip_prefix("# "))
        {
            rest.trim().to_string()
        } else if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            format!("· {}", rest.trim())
        } else {
            trimmed.to_string()
        };
        if formatted.is_empty() {
            continue;
        }
        if lines.len() >= max_lines {
            truncated = true;
            break;
        }
        lines.push(formatted);
    }

    if lines.is_empty() {
        lines.push("Bu sürüm için sürüm notu paylaşılmamış.".to_string());
    }
    (lines, truncated)
}

fn should_show_staged_update_banner(
    route: &Route,
    update_downloading: bool,
    has_update_error: bool,
    staged: Option<&StagedUpdate>,
    dismissed_version: Option<&str>,
) -> bool {
    if matches!(route, Route::Player) || update_downloading || has_update_error {
        return false;
    }
    staged.is_some_and(|s| dismissed_version != Some(s.version.as_str()))
}

/// Renders the calm 38px frosted GitHub Auto-Updater notification strip directly beneath the
/// topbar whenever a newer release is available or pre-staged (never rendered during Cinema Player).
fn render_update_banner(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> Option<AnyElement> {
    if matches!(app.route, Route::Player) {
        return None;
    }

    let show_staged = should_show_staged_update_banner(
        &app.route,
        app.update_downloading,
        app.update_error.is_some(),
        app.update_staged.as_ref(),
        app.config.dismissed_update_version.as_deref(),
    );

    let fallback_info: Option<&ReleaseInfo> = app.update_available.as_ref().or_else(|| {
        match app.update_check_outcome.as_ref() {
            Some(UpdateCheckOutcome::UpdateAvailable(r)) => Some(r),
            _ => None,
        }
    });

    let (version_str, dl_url, notes_info): (String, String, Option<&ReleaseInfo>) =
        if app.update_downloading {
            let ver = fallback_info
                .map(|r| r.version.clone())
                .or_else(|| app.update_staged.as_ref().map(|s| s.version.clone()))?;
            let url = fallback_info
                .map(|r| r.html_url.as_str())
                .filter(|u| !u.trim().is_empty())
                .unwrap_or(GITHUB_RELEASES_URL)
                .to_string();
            (ver, url, fallback_info)
        } else if app.update_error.is_some() {
            let ver = fallback_info
                .map(|r| r.version.clone())
                .or_else(|| app.update_staged.as_ref().map(|s| s.version.clone()))
                .unwrap_or_else(|| APP_VERSION.to_string());
            let url = fallback_info
                .map(|r| r.html_url.as_str())
                .filter(|u| !u.trim().is_empty())
                .unwrap_or(GITHUB_RELEASES_URL)
                .to_string();
            (ver, url, fallback_info)
        } else if show_staged {
            let staged = app.update_staged.as_ref()?;
            let notes = app.update_available.as_ref();
            let url = notes
                .map(|r| r.html_url.as_str())
                .filter(|u| !u.trim().is_empty())
                .unwrap_or(GITHUB_RELEASES_URL)
                .to_string();
            (staged.version.clone(), url, notes)
        } else {
            let avail = app.update_available.as_ref()?;
            if app.config.dismissed_update_version.as_deref() == Some(avail.version.as_str()) {
                return None;
            }
            let url = if avail.html_url.trim().is_empty() {
                GITHUB_RELEASES_URL.to_string()
            } else {
                avail.html_url.clone()
            };
            (avail.version.clone(), url, Some(avail))
        };

    let notes_title = notes_info
        .and_then(|info| info.name.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(strip_forbidden_unicode_symbols)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("Sürüm Notları · v{version_str}"));

    let cta_hover = t.cta_bg_hover;
    let hover_control = t.bg_control_hover;
    let hover_border = t.border_strong;
    let text_primary = t.text_primary;
    let accent = t.accent;

    let strip = if app.update_downloading {
        let (phase_text, fill_ratio, stats_text) =
            format_update_mb_stats(app.update_progress.as_deref());

        div()
            .id("update-banner-strip")
            .w_full()
            .min_h(t.s(38.0))
            .px(t.s(28.0))
            .py(t.s(6.0))
            .bg(t.bg_glass)
            .border_b_1()
            .border_color(t.border_subtle)
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(t.s(12.0))
            .child(
                div()
                    .flex_1()
                    .min_w(t.s(220.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(t.s(8.0))
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded_full()
                            .bg(t.accent),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(t.s(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_primary)
                            .child(format!("v{version_str}")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(t.s(12.0))
                            .text_color(t.text_secondary)
                            .child(phase_text),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(t.s(10.0))
                    .child(
                        div()
                            .w(t.s(172.0))
                            .h(px(4.0))
                            .rounded_full()
                            .bg(rgba(0xffffff18))
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(fill_ratio))
                                    .rounded_full()
                                    .bg(t.accent),
                            ),
                    )
                    .child(
                        div()
                            .text_size(t.s(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_secondary)
                            .child(stats_text),
                    )
                    .child(
                        div()
                            .id("update-banner-cancel")
                            .h(t.s(26.0))
                            .px(t.s(11.0))
                            .rounded(t.pill_radius())
                            .bg(t.bg_control)
                            .border_1()
                            .border_color(t.border_subtle)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(t.s(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_primary)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_control).border_color(hover_border))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_in_app_update(cx);
                            }))
                            .child("İptal"),
                    ),
            )
            .into_any_element()
    } else if let Some(err_msg) = app.update_error.as_ref() {
        let fallback_url = dl_url.clone();

        div()
            .id("update-banner-strip")
            .w_full()
            .min_h(t.s(38.0))
            .px(t.s(28.0))
            .py(t.s(6.0))
            .bg(t.bg_glass)
            .border_b_1()
            .border_color(t.border_subtle)
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(t.s(12.0))
            .child(
                div()
                    .flex_1()
                    .min_w(t.s(220.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(t.s(8.0))
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded_full()
                            .bg(t.status_err),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(t.s(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.status_err)
                            .child(err_msg.clone()),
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
                            .id("update-banner-retry")
                            .h(t.s(26.0))
                            .px(t.s(12.0))
                            .rounded(t.pill_radius())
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
                                this.start_in_app_update(cx);
                            }))
                            .child("Tekrar Dene"),
                    )
                    .child(
                        div()
                            .id("update-banner-github-fallback")
                            .h(t.s(26.0))
                            .px(t.s(11.0))
                            .rounded(t.pill_radius())
                            .bg(t.bg_control)
                            .border_1()
                            .border_color(t.border_subtle)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(t.s(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_primary)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_control).border_color(hover_border))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_release_download_url(fallback_url.clone(), cx);
                            }))
                            .child("GitHub'dan İndir"),
                    )
                    .child(
                        div()
                            .id("update-banner-dismiss-err")
                            .w(t.s(24.0))
                            .h(t.s(24.0))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_control))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.update_error = None;
                                if this.update_available.is_none() {
                                    if let Some(staged) = this.update_staged.as_ref() {
                                        let ver = staged.version.clone();
                                        this.update_config(
                                            |c| c.dismissed_update_version = Some(ver),
                                            cx,
                                        );
                                    }
                                }
                                this.dismiss_update_banner(cx);
                            }))
                            .child(icon_close(t.s(10.0), t.text_muted)),
                    ),
            )
            .into_any_element()
    } else if show_staged {
        let notes_expanded = app.update_notes_expanded;
        let has_notes = app.update_available.is_some();

        div()
            .id("update-banner-strip")
            .w_full()
            .min_h(t.s(38.0))
            .px(t.s(28.0))
            .py(t.s(6.0))
            .bg(t.bg_glass)
            .border_b_1()
            .border_color(t.border_subtle)
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(t.s(12.0))
            .child(
                div()
                    .flex_1()
                    .min_w(t.s(220.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(t.s(8.0))
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded_full()
                            .bg(t.status_ok),
                    )
                    .child(
                        div()
                            .text_size(t.s(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_primary)
                            .truncate()
                            .child(format!("v{version_str} Hazır (İndirildi)")),
                    )
                    .child(
                        div()
                            .text_size(t.s(11.5))
                            .text_color(t.text_muted)
                            .truncate()
                            .child(format!("· Mevcut v{APP_VERSION}")),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(t.s(8.0))
                    .child(
                        div()
                            .id("update-banner-apply-staged")
                            .h(t.s(26.0))
                            .px(t.s(13.0))
                            .rounded(t.pill_radius())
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
                                this.apply_ready_staged_update(cx);
                            }))
                            .child("Yeniden Başlat ve Güncelle (<1 sn)"),
                    )
                    .when(has_notes, |row| {
                        row.child(
                            div()
                                .id("update-banner-notes")
                                .h(t.s(26.0))
                                .px(t.s(11.0))
                                .rounded(t.pill_radius())
                                .bg(if notes_expanded {
                                    t.bg_control_hover
                                } else {
                                    t.bg_control
                                })
                                .border_1()
                                .border_color(if notes_expanded {
                                    t.border_strong
                                } else {
                                    t.border_hairline
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(t.s(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if notes_expanded {
                                    t.text_primary
                                } else {
                                    t.text_secondary
                                })
                                .cursor_pointer()
                                .hover(move |s| {
                                    s.bg(hover_control)
                                        .border_color(hover_border)
                                        .text_color(text_primary)
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_update_notes(cx);
                                }))
                                .child(if notes_expanded {
                                    "Notları Gizle"
                                } else {
                                    "Notlar"
                                }),
                        )
                    })
                    .child(
                        div()
                            .id("update-banner-dismiss-staged")
                            .w(t.s(24.0))
                            .h(t.s(24.0))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_control))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.update_available.is_none() {
                                    if let Some(staged) = this.update_staged.as_ref() {
                                        let ver = staged.version.clone();
                                        this.update_config(
                                            |c| c.dismissed_update_version = Some(ver),
                                            cx,
                                        );
                                    }
                                }
                                this.dismiss_update_banner(cx);
                            }))
                            .child(icon_close(t.s(10.0), t.text_muted)),
                    ),
            )
            .into_any_element()
    } else {
        let notes_expanded = app.update_notes_expanded;

        div()
            .id("update-banner-strip")
            .w_full()
            .min_h(t.s(38.0))
            .px(t.s(28.0))
            .py(t.s(6.0))
            .bg(t.bg_glass)
            .border_b_1()
            .border_color(t.border_subtle)
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(t.s(12.0))
            .child(
                div()
                    .flex_1()
                    .min_w(t.s(220.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(t.s(8.0))
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded_full()
                            .bg(t.accent),
                    )
                    .child(
                        div()
                            .text_size(t.s(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_primary)
                            .truncate()
                            .child(format!("Yeni Sürüm Hazır: v{version_str}")),
                    )
                    .child(
                        div()
                            .text_size(t.s(11.5))
                            .text_color(t.text_muted)
                            .truncate()
                            .child(format!("· Mevcut v{APP_VERSION}")),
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
                            .id("update-banner-install")
                            .h(t.s(26.0))
                            .px(t.s(13.0))
                            .rounded(t.pill_radius())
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
                                this.start_in_app_update(cx);
                            }))
                            .child("Şimdi Güncelle"),
                    )
                    .child(
                        div()
                            .id("update-banner-notes")
                            .h(t.s(26.0))
                            .px(t.s(11.0))
                            .rounded(t.pill_radius())
                            .bg(if notes_expanded {
                                t.bg_control_hover
                            } else {
                                t.bg_control
                            })
                            .border_1()
                            .border_color(if notes_expanded {
                                t.border_strong
                            } else {
                                t.border_hairline
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(t.s(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if notes_expanded {
                                t.text_primary
                            } else {
                                t.text_secondary
                            })
                            .cursor_pointer()
                            .hover(move |s| {
                                s.bg(hover_control)
                                    .border_color(hover_border)
                                    .text_color(text_primary)
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_update_notes(cx);
                            }))
                            .child(if notes_expanded {
                                "Notları Gizle"
                            } else {
                                "Notlar"
                            }),
                    )
                    .child(
                        div()
                            .id("update-banner-dismiss")
                            .w(t.s(24.0))
                            .h(t.s(24.0))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_control))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.dismiss_update_banner(cx);
                            }))
                            .child(icon_close(t.s(10.0), t.text_muted)),
                    ),
            )
            .into_any_element()
    };

    let notes_card = if app.update_notes_expanded {
        notes_info.map(|info| {
            let (preview_lines, was_truncated) =
                format_release_notes_preview(info.body.as_deref(), 12);
            let full_notes_url = dl_url.clone();

            div()
                .id("update-banner-notes-card")
                .w_full()
                .px(t.s(28.0))
                .py(t.s(12.0))
                .bg(t.bg_elevated)
                .border_b_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_col()
                .gap(t.s(8.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(t.s(10.0))
                        .child(
                            div()
                                .text_size(t.s(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_primary)
                                .child(notes_title),
                        )
                        .child(
                            div()
                                .id("update-banner-full-notes")
                                .text_size(t.s(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_secondary)
                                .cursor_pointer()
                                .hover(move |s| s.text_color(accent).underline())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_release_download_url(full_notes_url.clone(), cx);
                                }))
                                .child("GitHub'da Tüm Notları Gör"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .children(preview_lines.into_iter().map(|line| {
                            div()
                                .text_size(t.s(11.5))
                                .line_height(t.s(16.5))
                                .text_color(t.text_secondary)
                                .child(line)
                        }))
                        .when(was_truncated, |col| {
                            col.child(
                                div()
                                    .pt(px(2.0))
                                    .text_size(t.s(11.0))
                                    .text_color(t.text_muted)
                                    .child("..."),
                            )
                        }),
                )
                .into_any_element()
        })
    } else {
        None
    };

    Some(
        div()
            .w_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .child(strip)
            .when_some(notes_card, |col, card| col.child(card))
            .into_any_element(),
    )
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

#[cfg(test)]
mod tests {
    use super::{
        format_release_notes_preview, format_update_mb_stats, play_blocking_bootstrap_strip_model,
        should_show_staged_update_banner, topbar_bootstrap_pill_state, TopbarBootstrapPillState,
    };
    use crate::app::{FirstRunBootstrapState, Route};
    use crate::core::runtime_bootstrap::RuntimeComponent;
    use crate::core::updater::{StagedUpdate, UpdateProgress};
    use std::path::PathBuf;
    use std::sync::atomic::Ordering;

    #[test]
    fn release_notes_preview_truncates_and_cleans_markdown() {
        let raw = "### Yenilikler\n- 1-Click Güncelleyici\n- Addons Hub\n\n- Satır 4\n- Satır 5\n";
        let (lines, truncated) = format_release_notes_preview(Some(raw), 3);
        assert!(truncated);
        assert_eq!(
            lines,
            vec!["Yenilikler", "· 1-Click Güncelleyici", "· Addons Hub"]
        );

        let (empty_lines, empty_trunc) = format_release_notes_preview(None, 12);
        assert!(!empty_trunc);
        assert_eq!(empty_lines.len(), 1);
    }

    #[test]
    fn update_progress_metrics_format_cleanly() {
        let p = UpdateProgress::new(10 * 1024 * 1024);
        p.downloaded_bytes
            .store(5 * 1024 * 1024, Ordering::Relaxed);
        p.set_phase("Paket indiriliyor...");
        let (phase, fill, stats) = format_update_mb_stats(Some(&p));
        assert_eq!(phase, "Paket indiriliyor...");
        assert!((fill - 0.5).abs() < 0.02);
        assert_eq!(stats, "50% · 5.0 / 10.0 MB");
    }

    #[test]
    fn topbar_bootstrap_pill_is_calm_and_player_hidden() {
        assert_eq!(
            topbar_bootstrap_pill_state(&Route::Home, &FirstRunBootstrapState::Idle),
            None
        );
        assert_eq!(
            topbar_bootstrap_pill_state(&Route::Home, &FirstRunBootstrapState::Probing),
            None
        );
        assert_eq!(
            topbar_bootstrap_pill_state(&Route::Home, &FirstRunBootstrapState::Ready),
            None
        );

        let running = FirstRunBootstrapState::Running {
            active: RuntimeComponent::Libmpv,
            completed_steps: 0,
            total_steps: 2,
            percent: 42,
            label: "Video motoru indiriliyor...".to_string(),
            blocks_playback: false,
        };
        assert_eq!(
            topbar_bootstrap_pill_state(&Route::Player, &running),
            None
        );
        match topbar_bootstrap_pill_state(&Route::Home, &running) {
            Some(TopbarBootstrapPillState::Running { label, fill }) => {
                assert_eq!(label, "Kurulum: Video Motoru (libmpv) %42");
                assert!((fill - 0.42).abs() < 0.01);
            }
            other => panic!("unexpected pill state: {other:?}"),
        }

        let failed = FirstRunBootstrapState::Failed {
            component: RuntimeComponent::Ffmpeg,
            message: "Ağ hatası".to_string(),
        };
        assert_eq!(
            topbar_bootstrap_pill_state(&Route::Settings, &failed),
            Some(TopbarBootstrapPillState::Failed {
                label: "Kurulum eksik"
            })
        );
        assert_eq!(topbar_bootstrap_pill_state(&Route::Player, &failed), None);
    }

    #[test]
    fn play_blocking_strip_only_renders_outside_player_when_blocking() {
        let non_blocking = FirstRunBootstrapState::Running {
            active: RuntimeComponent::StreamingServer,
            completed_steps: 0,
            total_steps: 1,
            percent: 60,
            label: "P2P sunucu hazırlanıyor".to_string(),
            blocks_playback: false,
        };
        assert_eq!(
            play_blocking_bootstrap_strip_model(&Route::Home, &non_blocking),
            None
        );

        let blocking = FirstRunBootstrapState::Running {
            active: RuntimeComponent::Libmpv,
            completed_steps: 0,
            total_steps: 1,
            percent: 75,
            label: "Video motoru indiriliyor".to_string(),
            blocks_playback: true,
        };
        assert_eq!(
            play_blocking_bootstrap_strip_model(&Route::Player, &blocking),
            None
        );
        let model = play_blocking_bootstrap_strip_model(&Route::Home, &blocking)
            .expect("blocking strip should be visible on Home");
        assert_eq!(
            model.text,
            "Video motoru indiriliyor · %75 · Hazır olunca otomatik başlayacak"
        );
        assert!((model.fill - 0.75).abs() < 0.01);
    }

    #[test]
    fn staged_update_banner_respects_player_dismiss_and_download_guards() {
        let staged = StagedUpdate {
            version: "0.6.1".to_string(),
            staged_exe_path: PathBuf::from("aether-gpui.new.exe"),
            target_exe_path: PathBuf::from("aether-gpui.exe"),
        };
        assert!(should_show_staged_update_banner(
            &Route::Home,
            false,
            false,
            Some(&staged),
            None
        ));
        assert!(!should_show_staged_update_banner(
            &Route::Player,
            false,
            false,
            Some(&staged),
            None
        ));
        assert!(!should_show_staged_update_banner(
            &Route::Home,
            true,
            false,
            Some(&staged),
            None
        ));
        assert!(!should_show_staged_update_banner(
            &Route::Home,
            false,
            true,
            Some(&staged),
            None
        ));
        assert!(!should_show_staged_update_banner(
            &Route::Home,
            false,
            false,
            Some(&staged),
            Some("0.6.1")
        ));
        assert!(should_show_staged_update_banner(
            &Route::Home,
            false,
            false,
            Some(&staged),
            Some("0.5.9")
        ));
    }
}
