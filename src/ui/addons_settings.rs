use gpui::{
    div, img, prelude::*, px, rgba, AnyElement, Context, FontWeight, ObjectFit, ScrollEvent,
    SharedString,
};

use crate::api::stremio::{extract_url_host, AddonHealthStatus};
use crate::app::{ActiveInput, AetherApp, SettingsTab};
use crate::core::config::{
    AiSubtitleProvider, AiSubtitleTone, HoverDelayMode, PreferredLang, StreamProfile,
    SubtitleStylePreset, ThemeId, UiScale,
};
use crate::core::updater::{UpdateCheckOutcome, APP_VERSION};
use crate::ui::image_cache::DEFAULT_MAX_IMAGES;
use crate::ui::render_text_tab;
use crate::ui::theme::ThemeTokens;

// ============================================================================
// EKLENTİLER (ADDONS + HEALTH SCANNER + STREMIO LOGIN)
// ============================================================================

pub fn render_addons(app: &AetherApp, t: &ThemeTokens, cx: &mut Context<AetherApp>) -> AnyElement {
    let hover_bg = t.bg_surface_hover;
    let cta_hover = t.cta_bg_hover;

    let ok_count = app
        .health_results
        .iter()
        .filter(|r| r.status == AddonHealthStatus::Healthy)
        .count();
    let slow_count = app
        .health_results
        .iter()
        .filter(|r| r.status == AddonHealthStatus::Slow)
        .count();
    let err_count = app
        .health_results
        .iter()
        .filter(|r| r.status == AddonHealthStatus::Error)
        .count();

    let server_summary = if app.server_starting {
        "Başlatılıyor...".to_string()
    } else {
        match app.server_health.as_ref() {
            Some(h) if h.online => format!(
                "Çevrimiçi · v{} · {} ms ({})",
                h.server_version.as_deref().unwrap_or("?"),
                h.latency_ms,
                h.base_url
            ),
            Some(h) => format!("Çevrimdışı ({}) — Başlatmak için tıklayın", h.base_url),
            None => "Kontrol ediliyor...".to_string(),
        }
    };
    let server_online = app.server_health.as_ref().map(|h| h.online).unwrap_or(false);

    div()
        .id("addons-scroll-root")
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        .track_scroll(app.addons_scroll.handle())
        .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
            if this.addons_scroll.on_vertical_wheel(ev) {
                this.note_scroll_activity();
                cx.stop_propagation();
                cx.notify();
            }
        }))
        .child(
            div()
                .w_full()
                .flex_shrink_0()
                .px(t.s(28.0))
                .py(t.s(24.0))
                .pb(t.s(56.0))
                .flex()
                .flex_col()
                .gap(t.s(20.0))
                // Header
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_end()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_size(t.s(26.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(t.text_primary)
                                        .child("Eklentiler"),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(12.5))
                                        .text_color(t.text_secondary)
                                        .child("Canlı sağlık taraması, Stremio hesap senkronizasyonu ve özel manifest kurulumu"),
                                ),
                        )
                        // Local Streaming Server health pill
                        .child(
                            div()
                                .id("addons-refresh-server")
                                .px(t.s(12.0))
                                .py(t.s(7.0))
                                .rounded(t.pill_radius())
                                .bg(t.bg_elevated)
                                .border_1()
                                .border_color(t.border_subtle)
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(8.0))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.ensure_streaming_server_ready_interactive(cx);
                                }))
                                .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(
                                    if server_online {
                                        t.status_ok
                                    } else if app.server_starting {
                                        t.status_warn
                                    } else {
                                        t.text_muted
                                    },
                                ))
                                .child(
                                    div()
                                        .text_size(t.s(11.5))
                                        .text_color(t.text_secondary)
                                        .child(format!("Streaming Server: {server_summary}")),
                                ),
                        ),
                )
                // Row 1: Two side-by-side cards (Stremio Account Login + Custom Addon URL)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(t.s(16.0))
                        .child(render_stremio_account_card(app, t, cx))
                        .child(render_custom_addon_card(app, t, cx)),
                )
                // Row 2: Live Addon Health Scanner Bar
                .child(
                    div()
                        .p(t.s(16.0))
                        .rounded(t.panel_radius())
                        .bg(t.bg_elevated)
                        .border_1()
                        .border_color(t.border_subtle)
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
                                .items_center()
                                .gap(t.s(12.0))
                                .child(
                                    div()
                                        .id("addons-run-health-scan")
                                        .px(t.s(16.0))
                                        .py(t.s(8.0))
                                        .rounded(t.pill_radius())
                                        .bg(t.cta_bg)
                                        .text_color(t.cta_text)
                                        .text_size(t.s(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(cta_hover))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.run_addon_health_scan(cx);
                                        }))
                                        .child(if app.health_scanning {
                                            "Taranıyor..."
                                        } else {
                                            "Sağlık Taraması"
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(t.s(10.0))
                                        .child(render_stat_pill(
                                            "Sağlıklı",
                                            ok_count,
                                            t.status_ok,
                                            t,
                                        ))
                                        .child(render_stat_pill(
                                            "Yavaş",
                                            slow_count,
                                            t.status_warn,
                                            t,
                                        ))
                                        .child(render_stat_pill(
                                            "Hatalı",
                                            err_count,
                                            t.status_err,
                                            t,
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .id("addons-filter-errors")
                                .px(t.s(12.0))
                                .py(t.s(7.0))
                                .rounded(t.pill_radius())
                                .bg(if app.health_only_errors {
                                    t.cta_bg
                                } else {
                                    t.bg_surface
                                })
                                .border_1()
                                .border_color(if app.health_only_errors {
                                    t.cta_bg
                                } else {
                                    t.border_subtle
                                })
                                .text_size(t.s(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if app.health_only_errors {
                                    t.cta_text
                                } else {
                                    t.text_secondary
                                })
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.health_only_errors = !this.health_only_errors;
                                    cx.notify();
                                }))
                                .child("Sadece Hatalılar"),
                        ),
                )
                // Row 3: Installed Addon List
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(t.s(10.0))
                        .children(app.session.addons.iter().enumerate().filter_map(
                            |(idx, addon)| {
                                let health = app.health_results.iter().find(|r| {
                                    r.transport_url.eq_ignore_ascii_case(&addon.transport_url)
                                });
                                if app.health_only_errors {
                                    let is_err = health
                                        .map(|h| h.status == AddonHealthStatus::Error)
                                        .unwrap_or(false);
                                    if !is_err {
                                        return None;
                                    }
                                }

                                let url_toggle = addon.transport_url.clone();
                                let url_remove = addon.transport_url.clone();
                                let host = extract_url_host(&addon.transport_url);
                                let resources = addon.resources.join(" · ");
                                let enabled = addon.enabled;
                                let is_debrid = addon.is_debrid_addon();
                                let has_debrid = app.config.has_debrid;

                                Some(
                                    div()
                                        .px(t.s(16.0))
                                        .py(t.s(13.0))
                                        .rounded(t.card_radius())
                                        .bg(t.bg_elevated)
                                        .border_1()
                                        .border_color(t.border_subtle)
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(t.s(14.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_col()
                                                .gap(px(4.0))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(t.s(8.0))
                                                        .child(
                                                            div()
                                                                .text_size(t.s(14.0))
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(if enabled {
                                                                    t.text_primary
                                                                } else {
                                                                    t.text_muted
                                                                })
                                                                .child(addon.name.clone()),
                                                        )
                                                        .when(!addon.version.is_empty(), |el| {
                                                            el.child(
                                                                div()
                                                                    .text_size(t.s(11.0))
                                                                    .text_color(t.text_muted)
                                                                    .child(format!(
                                                                        "v{}",
                                                                        addon.version
                                                                    )),
                                                            )
                                                        })
                                                        .when(addon.official, |el| {
                                                            el.child(
                                                                div()
                                                                    .px(px(7.0))
                                                                    .py(px(1.0))
                                                                    .rounded_full()
                                                                    .bg(t.bg_surface)
                                                                    .text_size(t.s(10.0))
                                                                    .text_color(t.text_secondary)
                                                                    .child("Resmi"),
                                                            )
                                                        })
                                                        .when(is_debrid, |el| {
                                                            el.child(
                                                                div()
                                                                    .px(px(7.0))
                                                                    .py(px(1.0))
                                                                    .rounded_full()
                                                                    .bg(t.bg_surface)
                                                                    .border_1()
                                                                    .border_color(t.border_subtle)
                                                                    .text_size(t.s(10.0))
                                                                    .font_weight(
                                                                        FontWeight::MEDIUM,
                                                                    )
                                                                    .text_color(t.text_muted)
                                                                    .child(if has_debrid {
                                                                        "Debrid"
                                                                    } else {
                                                                        "Debrid · Pasif"
                                                                    }),
                                                            )
                                                        }),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(t.s(11.5))
                                                        .text_color(t.text_muted)
                                                        .truncate()
                                                        .child(format!("{host} · {resources}")),
                                                )
                                                .when_some(health, |el, h| {
                                                    if h.status == AddonHealthStatus::Error {
                                                        el.child(
                                                            div()
                                                                .text_size(t.s(11.0))
                                                                .text_color(t.status_err)
                                                                .truncate()
                                                                .child(h.diagnostic.clone()),
                                                        )
                                                    } else {
                                                        el
                                                    }
                                                }),
                                        )
                                        // Right side: Live Health Badge + Enable Toggle + Remove
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(t.s(8.0))
                                                .when_some(health, |el, h| {
                                                    let (fg, bg) = match h.status {
                                                        AddonHealthStatus::Healthy => {
                                                            (t.status_ok, t.status_ok_bg)
                                                        }
                                                        AddonHealthStatus::Slow => {
                                                            (t.status_warn, t.status_warn_bg)
                                                        }
                                                        AddonHealthStatus::Error => {
                                                            (t.status_err, t.status_err_bg)
                                                        }
                                                    };
                                                    el.child(
                                                        div()
                                                            .px(t.s(10.0))
                                                            .py(t.s(5.0))
                                                            .rounded(t.pill_radius())
                                                            .bg(bg)
                                                            .border_1()
                                                            .border_color(t.border_subtle)
                                                            .flex()
                                                            .flex_row()
                                                            .items_center()
                                                            .gap(px(6.0))
                                                            .child(
                                                                div()
                                                                    .w(px(6.0))
                                                                    .h(px(6.0))
                                                                    .rounded_full()
                                                                    .bg(fg),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_size(t.s(11.0))
                                                                    .font_weight(
                                                                        FontWeight::MEDIUM,
                                                                    )
                                                                    .text_color(fg)
                                                                    .child(h.summary_badge(false)),
                                                            ),
                                                    )
                                                })
                                                .child(
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "addon-toggle-{idx}"
                                                        )))
                                                        .px(t.s(10.0))
                                                        .py(t.s(6.0))
                                                        .rounded(t.pill_radius())
                                                        .bg(t.bg_surface)
                                                        .border_1()
                                                        .border_color(t.border_subtle)
                                                        .text_size(t.s(11.0))
                                                        .text_color(if enabled {
                                                            t.text_primary
                                                        } else {
                                                            t.text_muted
                                                        })
                                                        .cursor_pointer()
                                                        .hover(move |s| s.bg(hover_bg))
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.toggle_addon_enabled(
                                                                    url_toggle.clone(),
                                                                    cx,
                                                                );
                                                            },
                                                        ))
                                                        .child(if enabled { "Aktif" } else { "Pasif" }),
                                                )
                                                .when(!addon.official, |el| {
                                                    el.child(
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "addon-del-{idx}"
                                                            )))
                                                            .px(t.s(10.0))
                                                            .py(t.s(6.0))
                                                            .rounded(t.pill_radius())
                                                            .bg(t.bg_base)
                                                            .border_1()
                                                            .border_color(t.border_subtle)
                                                            .text_size(t.s(11.0))
                                                            .text_color(t.text_muted)
                                                            .cursor_pointer()
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.remove_addon(
                                                                        url_remove.clone(),
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child("Kaldır"),
                                                    )
                                                }),
                                        ),
                                )
                            },
                        )),
                ),
        )
        .into_any_element()
}

fn render_stremio_account_card(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let email_focused = app.active_input == ActiveInput::LoginEmail;
    let pass_focused = app.active_input == ActiveInput::LoginPassword;
    let cta_hover = t.cta_bg_hover;
    let hover_bg = t.bg_surface_hover;

    let masked_pw: String = "*".repeat(app.login_password.chars().count());

    div()
        .flex_1()
        .min_w_0()
        .p(t.s(18.0))
        .rounded(t.panel_radius())
        .bg(t.bg_elevated)
        .border_1()
        .border_color(t.border_subtle)
        .flex()
        .flex_col()
        .gap(t.s(12.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .text_size(t.s(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_primary)
                        .child("Stremio Hesap Girişi"),
                )
                .child(
                    div()
                        .text_size(t.s(11.5))
                        .text_color(t.text_muted)
                        .child(if app.session.is_authenticated() {
                            format!("Bağlı kullanıcı: {}", app.session.display_username())
                        } else {
                            "Gerçek eklentilerinizi ve bulut kütüphanenizi otomatik eşitleyin".to_string()
                        }),
                ),
        )
        .child(if app.session.is_authenticated() {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(8.0))
                .child(
                    div()
                        .id("stremio-sync-btn")
                        .px(t.s(14.0))
                        .py(t.s(8.0))
                        .rounded(t.pill_radius())
                        .bg(t.cta_bg)
                        .text_color(t.cta_text)
                        .text_size(t.s(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .hover(move |s| s.bg(cta_hover))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.sync_stremio_account(cx);
                        }))
                        .child(if app.login_busy {
                            "Eşitleniyor..."
                        } else {
                            "Eklentileri ve Kütüphaneyi Eşitle"
                        }),
                )
                .child(
                    div()
                        .id("stremio-logout-btn")
                        .px(t.s(14.0))
                        .py(t.s(8.0))
                        .rounded(t.pill_radius())
                        .bg(t.bg_surface)
                        .border_1()
                        .border_color(t.border_subtle)
                        .text_size(t.s(12.0))
                        .text_color(t.text_secondary)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.logout_stremio(cx);
                        }))
                        .child("Çıkış Yap"),
                )
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap(t.s(8.0))
                // Email input
                .child(
                    div()
                        .id("stremio-email-input")
                        .h(t.s(36.0))
                        .px(t.s(12.0))
                        .rounded(t.button_radius())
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
                            this.focus_input(ActiveInput::LoginEmail, window, cx);
                        }))
                        .child(
                            div()
                                .text_size(t.s(12.0))
                                .text_color(if app.login_email.is_empty() {
                                    t.text_muted
                                } else {
                                    t.text_primary
                                })
                                .truncate()
                                .child(if app.login_email.is_empty() {
                                    "E-posta adresi...".to_string()
                                } else if email_focused {
                                    format!("{}|", app.login_email)
                                } else {
                                    app.login_email.clone()
                                }),
                        ),
                )
                // Password input
                .child(
                    div()
                        .id("stremio-password-input")
                        .h(t.s(36.0))
                        .px(t.s(12.0))
                        .rounded(t.button_radius())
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
                            this.focus_input(ActiveInput::LoginPassword, window, cx);
                        }))
                        .child(
                            div()
                                .text_size(t.s(12.0))
                                .text_color(if app.login_password.is_empty() {
                                    t.text_muted
                                } else {
                                    t.text_primary
                                })
                                .truncate()
                                .child(if app.login_password.is_empty() {
                                    "Şifre...".to_string()
                                } else if pass_focused {
                                    format!("{masked_pw}|")
                                } else {
                                    masked_pw
                                }),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(t.s(8.0))
                        .child(
                            div()
                                .id("stremio-login-submit")
                                .flex_1()
                                .h(t.s(36.0))
                                .px(t.s(14.0))
                                .rounded(t.pill_radius())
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
                                    this.submit_stremio_login(cx);
                                }))
                                .child(if app.login_busy {
                                    "Giriş Yapılıyor..."
                                } else {
                                    "E-posta ile Giriş"
                                }),
                        )
                        .child(
                            div()
                                .id("stremio-addons-link-btn")
                                .h(t.s(36.0))
                                .px(t.s(14.0))
                                .rounded(t.pill_radius())
                                .bg(t.bg_surface)
                                .border_1()
                                .border_color(t.border_strong)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(t.s(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_primary)
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.navigate(crate::app::Route::Library, cx);
                                    this.start_stremio_link_login(cx);
                                }))
                                .child("Tarayıcı ile Bağlan"),
                        ),
                )
                .into_any_element()
        })
        .when_some(app.login_message.as_ref(), |el, msg| {
            el.child(
                div()
                    .text_size(t.s(11.5))
                    .text_color(t.text_secondary)
                    .child(msg.clone()),
            )
        })
        .into_any_element()
}

fn render_custom_addon_card(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let url_focused = app.active_input == ActiveInput::CustomAddonUrl;
    let cta_hover = t.cta_bg_hover;

    div()
        .flex_1()
        .min_w_0()
        .p(t.s(18.0))
        .rounded(t.panel_radius())
        .bg(t.bg_elevated)
        .border_1()
        .border_color(t.border_subtle)
        .flex()
        .flex_col()
        .justify_between()
        .gap(t.s(12.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .text_size(t.s(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_primary)
                        .child("Özel Eklenti Ekle"),
                )
                .child(
                    div()
                        .text_size(t.s(11.5))
                        .text_color(t.text_muted)
                        .child("manifest.json veya stremio:// bağlantısı yapıştırın (Ctrl+V destekli)"),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(t.s(8.0))
                .child(
                    div()
                        .id("custom-addon-url-input")
                        .h(t.s(36.0))
                        .px(t.s(12.0))
                        .rounded(t.button_radius())
                        .bg(t.bg_base)
                        .border_1()
                        .border_color(if url_focused {
                            t.border_focus
                        } else {
                            t.border_subtle
                        })
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.focus_input(ActiveInput::CustomAddonUrl, window, cx);
                        }))
                        .child(
                            div()
                                .text_size(t.s(12.0))
                                .text_color(if app.custom_addon_url.is_empty() {
                                    t.text_muted
                                } else {
                                    t.text_primary
                                })
                                .truncate()
                                .child(if app.custom_addon_url.is_empty() {
                                    "https://.../manifest.json".to_string()
                                } else if url_focused {
                                    format!("{}|", app.custom_addon_url)
                                } else {
                                    app.custom_addon_url.clone()
                                }),
                        ),
                )
                .child(
                    div()
                        .id("custom-addon-install-btn")
                        .h(t.s(36.0))
                        .px(t.s(16.0))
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
                            this.install_custom_addon(cx);
                        }))
                        .child(if app.addon_install_busy {
                            "Manifest Doğrulanıyor..."
                        } else {
                            "Eklentiyi Kur"
                        }),
                ),
        )
        .into_any_element()
}

fn render_stat_pill(label: &str, count: usize, color: gpui::Rgba, t: &ThemeTokens) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .px(t.s(10.0))
        .py(t.s(5.0))
        .rounded(t.pill_radius())
        .bg(t.bg_surface)
        .border_1()
        .border_color(t.border_subtle)
        .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(color))
        .child(
            div()
                .text_size(t.s(11.5))
                .text_color(t.text_secondary)
                .child(format!("{label} {count}")),
        )
        .into_any_element()
}

// ============================================================================
// AYARLAR (4-TAB BORDERLESS NAVIGATION + 120FPS SMOOTH SCROLL)
// ============================================================================

fn settings_tab_slug(tab: SettingsTab) -> &'static str {
    match tab {
        SettingsTab::Appearance => "appearance",
        SettingsTab::PlaybackGpu => "playback",
        SettingsTab::AiSubtitles => "ai",
        SettingsTab::BackupSystem => "backup",
    }
}

fn format_disk_cache_summary(stats: Option<&crate::DiskImageCacheStats>) -> String {
    match stats {
        Some(s) => {
            let mb = s.total_bytes as f64 / (1024.0 * 1024.0);
            format!("{} dosya · {:.1} MB", s.file_count, mb)
        }
        None => "Hesaplanıyor...".to_string(),
    }
}

fn format_ram_cache_summary(used: usize) -> String {
    format!("{used} / {DEFAULT_MAX_IMAGES} poster")
}

pub fn render_settings(app: &AetherApp, t: &ThemeTokens, cx: &mut Context<AetherApp>) -> AnyElement {
    let settings_max_w = if app.viewport_width_px >= 1800.0 {
        t.s(1120.0)
    } else {
        t.s(980.0)
    };

    div()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        // Sticky minimal header + 4-tab borderless underline navigation bar
        .child(
            div()
                .flex_shrink_0()
                .w_full()
                .px(t.s(28.0))
                .pt(t.s(22.0))
                .border_b_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_col()
                .gap(t.s(14.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(t.s(24.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(t.text_primary)
                                .child("Ayarlar"),
                        )
                        .child(
                            div()
                                .text_size(t.s(12.5))
                                .text_color(t.text_secondary)
                                .child("Tema, oynatma, AI altyazı motoru ve sistem önbelleği"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(22.0))
                        .children(SettingsTab::ALL.iter().map(|&tab| {
                            let active = app.settings_tab == tab;
                            render_text_tab(
                                format!("settings-tab-{}", settings_tab_slug(tab)),
                                tab.label_tr(),
                                None,
                                active,
                                t,
                                move |this, _, _, cx| {
                                    this.select_settings_tab(tab, cx);
                                },
                                cx,
                            )
                        })),
                ),
        )
        // 120fps smooth-scrolling active tab viewport
        .child(
            div()
                .id("settings-scroll-root")
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .overflow_hidden()
                .track_scroll(app.settings_scroll.handle())
                .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                    if this.settings_scroll.on_vertical_wheel(ev) {
                        this.note_scroll_activity();
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .w_full()
                        .flex_shrink_0()
                        .px(t.s(28.0))
                        .py(t.s(24.0))
                        .pb(t.s(56.0))
                        .child(
                            div()
                                .max_w(settings_max_w)
                                .flex()
                                .flex_col()
                                .gap(t.s(20.0))
                                .child(match app.settings_tab {
                                    SettingsTab::Appearance => {
                                        render_settings_appearance_tab(app, t, cx)
                                    }
                                    SettingsTab::PlaybackGpu => {
                                        render_settings_playback_gpu_tab(app, t, cx)
                                    }
                                    SettingsTab::AiSubtitles => {
                                        render_settings_ai_subtitles_tab(app, t, cx)
                                    }
                                    SettingsTab::BackupSystem => {
                                        render_settings_backup_system_tab(app, t, cx)
                                    }
                                }),
                        ),
                ),
        )
        .into_any_element()
}

fn render_settings_appearance_tab(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let hover_bg = t.bg_surface_hover;

    div()
        .flex()
        .flex_col()
        .gap(t.s(20.0))
        // 1. 5-Theme Live Swatch Switcher
        .child(
            div()
                .p(t.s(20.0))
                .rounded(t.panel_radius())
                .bg(t.bg_elevated)
                .border_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_col()
                .gap(t.s(14.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(t.s(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_primary)
                                .child("Sinema Teması"),
                        )
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .text_color(t.text_muted)
                                .child("Tüm yüzeylerde anlık palet geçişi"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap(t.s(10.0))
                        .children(ThemeId::ALL.iter().map(|&tid| {
                            let active = app.config.theme == tid;
                            let (name, desc, c_base, c_elev, c_acc) = ThemeTokens::swatch_meta(tid);
                            div()
                                .id(SharedString::from(format!(
                                    "settings-theme-{}",
                                    tid.id_str()
                                )))
                                .flex_1()
                                .min_w(t.s(164.0))
                                .p(t.s(13.0))
                                .rounded(t.card_radius())
                                .bg(if active {
                                    t.bg_surface_hover
                                } else {
                                    t.bg_surface
                                })
                                .border_1()
                                .border_color(if active {
                                    t.cta_bg
                                } else {
                                    t.border_hairline
                                })
                                .flex()
                                .flex_col()
                                .gap(t.s(8.0))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.set_theme(tid, cx);
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .flex()
                                                .flex_row()
                                                .gap(px(5.0))
                                                .child(
                                                    div()
                                                        .w(px(18.0))
                                                        .h(px(18.0))
                                                        .rounded(px(5.0))
                                                        .bg(c_base)
                                                        .border_1()
                                                        .border_color(t.border_strong),
                                                )
                                                .child(
                                                    div()
                                                        .w(px(18.0))
                                                        .h(px(18.0))
                                                        .rounded(px(5.0))
                                                        .bg(c_elev)
                                                        .border_1()
                                                        .border_color(t.border_subtle),
                                                )
                                                .child(
                                                    div()
                                                        .w(px(18.0))
                                                        .h(px(18.0))
                                                        .rounded(px(5.0))
                                                        .bg(c_acc),
                                                ),
                                        )
                                        .when(active, |el| {
                                            el.child(
                                                div()
                                                    .px(px(7.0))
                                                    .py(px(2.0))
                                                    .rounded_full()
                                                    .bg(t.cta_bg)
                                                    .text_color(t.cta_text)
                                                    .text_size(px(9.5))
                                                    .font_weight(FontWeight::BOLD)
                                                    .child("Aktif"),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_primary)
                                        .child(name),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(11.0))
                                        .text_color(t.text_muted)
                                        .line_clamp(2)
                                        .child(desc),
                                )
                        })),
                ),
        )
        // 2. Pencere ve Ön İzleme (Hover Delay + Start Maximized)
        .child(
            div()
                .p(t.s(20.0))
                .rounded(t.panel_radius())
                .bg(t.bg_elevated)
                .border_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_col()
                .gap(t.s(14.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(t.s(12.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(t.s(240.0))
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(t.s(13.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_primary)
                                        .child("Üzerine Gelince Fragman Gecikmesi"),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(11.5))
                                        .text_color(t.text_muted)
                                        .child("Fare hareketinde istenmeyen açılmaları önler; poster köşesindeki fragman ikonu her zaman anında açar"),
                                ),
                        )
                        .child(
                            div()
                                .p(px(3.0))
                                .rounded(px(10.0))
                                .bg(t.bg_base)
                                .border_1()
                                .border_color(t.border_hairline)
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(3.0))
                                .children(HoverDelayMode::ALL.iter().map(|&mode| {
                                    let active = app.config.hover_delay_mode == mode;
                                    div()
                                        .id(SharedString::from(format!(
                                            "settings-hover-delay-{:?}",
                                            mode
                                        )))
                                        .h(t.s(30.0))
                                        .px(t.s(12.0))
                                        .rounded(px(7.0))
                                        .bg(if active {
                                            t.cta_bg
                                        } else {
                                            rgba(0x00000000)
                                        })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(t.s(12.0))
                                        .font_weight(if active {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        })
                                        .text_color(if active {
                                            t.cta_text
                                        } else {
                                            t.text_secondary
                                        })
                                        .cursor_pointer()
                                        .hover(move |s| if active { s } else { s.bg(hover_bg) })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.update_config(|c| c.hover_delay_mode = mode, cx);
                                        }))
                                        .child(mode.short_label_tr())
                                })),
                        ),
                )
                .child(render_toggle_row(
                    "tog-start-maximized",
                    "Büyütülmüş Pencerede Başlat",
                    "Uygulamayı açılışta ekranı kaplayan geniş sinema yerleşimiyle başlatır",
                    app.config.start_maximized,
                    true,
                    t,
                    cx.listener(|this, _, _, cx| {
                        this.update_config(|c| c.start_maximized = !c.start_maximized, cx);
                    }),
                )),
        )
        // 3. Arayüz Ölçeği
        .child(
            div()
                .p(t.s(20.0))
                .rounded(t.panel_radius())
                .bg(t.bg_elevated)
                .border_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(t.s(12.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(t.s(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_primary)
                                .child("Arayüz Ölçeği"),
                        )
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .text_color(t.text_muted)
                                .child("Masaüstü veya 4K TV izleme mesafesine göre canlı ölçekleme"),
                        ),
                )
                .child(
                    div()
                        .p(px(3.0))
                        .rounded(px(10.0))
                        .bg(t.bg_base)
                        .border_1()
                        .border_color(t.border_hairline)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(3.0))
                        .children(UiScale::ALL.iter().map(|&sc| {
                            let active = app.config.scale == sc;
                            div()
                                .id(SharedString::from(format!(
                                    "settings-scale-{}",
                                    sc.label_en()
                                )))
                                .h(t.s(30.0))
                                .px(t.s(13.0))
                                .rounded(px(7.0))
                                .bg(if active {
                                    t.cta_bg
                                } else {
                                    rgba(0x00000000)
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(t.s(12.0))
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if active {
                                    t.cta_text
                                } else {
                                    t.text_secondary
                                })
                                .cursor_pointer()
                                .hover(move |s| if active { s } else { s.bg(hover_bg) })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.set_scale(sc, cx);
                                }))
                                .child(sc.label_tr())
                        })),
                ),
        )
        .into_any_element()
}

fn render_settings_playback_gpu_tab(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let hover_bg = t.bg_surface_hover;

    div()
        .flex()
        .flex_col()
        .gap(t.s(20.0))
        // 1. Akıllı Kaynak Profili + Tercih Edilen Dil & Altyazı Stili
        .child(
            div()
                .p(t.s(20.0))
                .rounded(t.panel_radius())
                .bg(t.bg_elevated)
                .border_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_col()
                .gap(t.s(16.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(t.s(12.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(t.s(13.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_primary)
                                        .child("Akıllı Kaynak Profili"),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(11.5))
                                        .text_color(t.text_muted)
                                        .child("Önerilen akış sıralama ve otomatik oynatma önceliği"),
                                ),
                        )
                        .child(
                            div()
                                .p(px(3.0))
                                .rounded(px(10.0))
                                .bg(t.bg_base)
                                .border_1()
                                .border_color(t.border_hairline)
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(3.0))
                                .children(StreamProfile::ALL.iter().map(|&prof| {
                                    let active = app.config.stream_profile == prof;
                                    div()
                                        .id(SharedString::from(format!(
                                            "settings-prof-{}",
                                            prof.label_en()
                                        )))
                                        .h(t.s(30.0))
                                        .px(t.s(13.0))
                                        .rounded(px(7.0))
                                        .bg(if active {
                                            t.cta_bg
                                        } else {
                                            rgba(0x00000000)
                                        })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(t.s(12.0))
                                        .font_weight(if active {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        })
                                        .text_color(if active {
                                            t.cta_text
                                        } else {
                                            t.text_secondary
                                        })
                                        .cursor_pointer()
                                        .hover(move |s| if active { s } else { s.bg(hover_bg) })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.update_config(|c| c.stream_profile = prof, cx);
                                        }))
                                        .child(prof.label_tr())
                                })),
                        ),
                )
                .child(
                    div()
                        .pt(t.s(14.0))
                        .border_t_1()
                        .border_color(t.border_hairline)
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(t.s(12.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(t.s(13.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_primary)
                                        .child("Tercih Edilen Dil ve Altyazı Stili"),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(11.5))
                                        .text_color(t.text_muted)
                                        .child("Ses/altyazı önceliği ve oynatıcı altyazı tipografisi"),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap(t.s(8.0))
                                .child(
                                    div()
                                        .p(px(3.0))
                                        .rounded(px(10.0))
                                        .bg(t.bg_base)
                                        .border_1()
                                        .border_color(t.border_hairline)
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(3.0))
                                        .children(
                                            [PreferredLang::Tr, PreferredLang::En].into_iter().map(
                                                |lang| {
                                                    let active = app.config.preferred_lang == lang;
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "settings-lang-{}",
                                                            lang.iso2()
                                                        )))
                                                        .h(t.s(28.0))
                                                        .px(t.s(11.0))
                                                        .rounded(px(7.0))
                                                        .bg(if active {
                                                            t.cta_bg
                                                        } else {
                                                            rgba(0x00000000)
                                                        })
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .text_size(t.s(11.5))
                                                        .font_weight(if active {
                                                            FontWeight::SEMIBOLD
                                                        } else {
                                                            FontWeight::MEDIUM
                                                        })
                                                        .text_color(if active {
                                                            t.cta_text
                                                        } else {
                                                            t.text_secondary
                                                        })
                                                        .cursor_pointer()
                                                        .hover(move |s| {
                                                            if active { s } else { s.bg(hover_bg) }
                                                        })
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.update_config(
                                                                    |c| c.preferred_lang = lang,
                                                                    cx,
                                                                );
                                                            },
                                                        ))
                                                        .child(lang.label())
                                                },
                                            ),
                                        ),
                                )
                                .child(
                                    div()
                                        .p(px(3.0))
                                        .rounded(px(10.0))
                                        .bg(t.bg_base)
                                        .border_1()
                                        .border_color(t.border_hairline)
                                        .flex()
                                        .flex_row()
                                        .flex_wrap()
                                        .items_center()
                                        .gap(px(3.0))
                                        .children(SubtitleStylePreset::ALL.iter().map(|&st| {
                                            let active = app.config.sub_style == st;
                                            div()
                                                .id(SharedString::from(format!(
                                                    "settings-subst-{}",
                                                    st.label_en()
                                                )))
                                                .h(t.s(28.0))
                                                .px(t.s(11.0))
                                                .rounded(px(7.0))
                                                .bg(if active {
                                                    t.bg_surface_hover
                                                } else {
                                                    rgba(0x00000000)
                                                })
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_size(t.s(11.5))
                                                .font_weight(if active {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::MEDIUM
                                                })
                                                .text_color(if active {
                                                    t.text_primary
                                                } else {
                                                    t.text_muted
                                                })
                                                .cursor_pointer()
                                                .hover(move |s| {
                                                    if active { s } else { s.bg(hover_bg) }
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.mpv_apply_sub_style(st.into(), cx);
                                                }))
                                                .child(st.label_tr())
                                        })),
                                ),
                        ),
                ),
        )
        // 2. Calm Hairline-Separated Playback, Subtitle & GPU Toggles
        .child(
            div()
                .p(t.s(20.0))
                .rounded(t.panel_radius())
                .bg(t.bg_elevated)
                .border_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(t.s(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_primary)
                        .pb(t.s(8.0))
                        .child("Oynatma, Altyazı ve GPU Shader"),
                )
                .child(render_toggle_row(
                    "tog-has-debrid",
                    "Debrid Aboneliği (RD+ / AD+ / TB+)",
                    "Aboneliğiniz yoksa kapalı tutun; ücretli Debrid eklentileri atlanır ve en iyi ücretsiz P2P/HTTP kaynakları önerilir.",
                    app.config.has_debrid,
                    false,
                    t,
                    cx.listener(|this, _, _, cx| {
                        this.toggle_has_debrid(cx);
                    }),
                ))
                .child(render_toggle_row(
                    "tog-auto-tr-content",
                    "Açıklama ve Yorumları Türkçeye Çevir",
                    "Film/dizi özetlerini, bölüm açıklamalarını ve yabancı IMDb yorumlarını otomatik Türkçeye çevirir",
                    app.config.auto_translate_tr,
                    true,
                    t,
                    cx.listener(|this, _, _, cx| {
                        this.toggle_auto_translate_tr(cx);
                    }),
                ))
                .child(render_toggle_row(
                    "tog-hover-trailer",
                    "Üzerine Gelince Büyük Ekranda Fragman",
                    "Seçili gecikme sonrası poster, Ana Sayfa vitrini veya Önizleme afişinde canlı fragmanı oynatır",
                    app.config.hover_trailer_preview,
                    true,
                    t,
                    cx.listener(|this, _, _, cx| {
                        this.toggle_hover_trailer_preview(cx);
                    }),
                ))
                .child(render_toggle_row(
                    "tog-autosync",
                    "Otomatik Stremio Senkronizasyonu",
                    "Uygulama açıldığında Stremio Kütüphanesi, kaldığınız bölümler ve eklentileri otomatik çeker",
                    app.config.auto_sync_stremio,
                    true,
                    t,
                    cx.listener(|this, _, _, cx| {
                        this.update_config(|c| c.auto_sync_stremio = !c.auto_sync_stremio, cx);
                    }),
                ))
                .child(render_toggle_row(
                    "tog-failover",
                    "Akıllı Otomatik Yedekleme (Failover)",
                    "İlk kaynak hata verir veya donarsa en iyi 2. ve 3. kaynağa otomatik geçer",
                    app.config.auto_play_failover,
                    true,
                    t,
                    cx.listener(|this, _, _, cx| {
                        this.update_config(
                            |c| c.auto_play_failover = !c.auto_play_failover,
                            cx,
                        );
                    }),
                ))
                .child(render_toggle_row(
                    "tog-autoload-sub",
                    "Otomatik Altyazı Eşleştirme",
                    "OpenSubtitles v3 ve TheSubtitleDB üzerinden en uyumlu sürümü otomatik yükler",
                    app.config.auto_load_sub,
                    true,
                    t,
                    cx.listener(|this, _, _, cx| {
                        this.update_config(|c| c.auto_load_sub = !c.auto_load_sub, cx);
                    }),
                ))
                .child(render_toggle_row(
                    "tog-dualsub",
                    "Çift Altyazı Modu (TR + EN)",
                    "İngilizce ve Türkçe altyazıyı aynı anda dengeli konumla gösterir",
                    app.config.dual_sub,
                    true,
                    t,
                    cx.listener(|this, _, _, cx| {
                        this.toggle_dual_subtitle(cx);
                    }),
                ))
                .child(render_toggle_row(
                    "tog-autoshader",
                    "İçeriğe Duyarlı Otomatik GPU Shader",
                    "Anime -> Anime4K, 1080p -> AMD CAS Netleştirme, 4K HDR -> Saf Görüntü",
                    app.config.auto_shader,
                    true,
                    t,
                    cx.listener(|this, _, _, cx| {
                        this.update_config(|c| c.auto_shader = !c.auto_shader, cx);
                    }),
                ))
                .child(render_toggle_row(
                    "tog-xray",
                    "X-Ray Bilgi Paneli",
                    "Oyuncular, bölüm özeti ve canlı libmpv çözünürlük/kodek verilerini gösterir",
                    app.config.xray_enabled,
                    true,
                    t,
                    cx.listener(|this, _, _, cx| {
                        this.update_config(|c| c.xray_enabled = !c.xray_enabled, cx);
                    }),
                ))
                .child(render_toggle_row(
                    "tog-skipintro",
                    "İntro Atla (TheIntroDB v4 & AniSkip v2)",
                    "Açılış jeneriği tespit edildiğinde oynatıcı çubuğunda atlama düğmesi gösterir",
                    app.config.skip_intro_enabled,
                    true,
                    t,
                    cx.listener(|this, _, _, cx| {
                        this.update_config(
                            |c| c.skip_intro_enabled = !c.skip_intro_enabled,
                            cx,
                        );
                    }),
                )),
        )
        .into_any_element()
}

fn render_settings_ai_subtitles_tab(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(t.s(18.0))
        // Dedicated toggle card right at the top — zero scrolling required!
        .child(
            div()
                .px(t.s(20.0))
                .py(t.s(12.0))
                .rounded(t.panel_radius())
                .bg(t.bg_elevated)
                .border_1()
                .border_color(t.border_hairline)
                .child(render_toggle_row(
                    "tog-autotranslate",
                    "Türkçe Eksikse AI Canlı Çeviri (EN -> TR)",
                    "Türkçe altyazı yoksa İngilizce sürümü yapılandırılmış AI motoru ile otomatik Türkçeye çevirir",
                    app.config.auto_translate_sub,
                    false,
                    t,
                    cx.listener(|this, _, _, cx| {
                        this.update_config(
                            |c| c.auto_translate_sub = !c.auto_translate_sub,
                            cx,
                        );
                    }),
                )),
        )
        // Full AI Altyazı Çevirisi configuration card directly below above the fold
        .child(render_ai_subtitle_settings_card(app, t, cx))
        .into_any_element()
}

fn render_settings_backup_system_tab(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let hover_bg = t.bg_surface_hover;
    let cta_hover = t.cta_bg_hover;
    let text_primary = t.text_primary;
    let accent = t.accent;
    let ram_summary = format_ram_cache_summary(app.ram_image_cache_len(cx));
    let disk_summary = format_disk_cache_summary(app.disk_cache_stats.as_ref());

    let mpv_ready = app.libmpv_available;
    let mpv_path_label = app
        .libmpv_path
        .as_deref()
        .unwrap_or("libmpv-2.dll sistem yolunda bulunamadı");
    let ffmpeg_ready = app.ffmpeg_available;
    let update_busy = app.update_check_busy;

    div()
        .flex()
        .flex_col()
        .gap(t.s(20.0))
        // 1. Sleek AetherPlayer Brand & Engine Card
        .child(
            div()
                .p(t.s(20.0))
                .rounded(t.panel_radius())
                .bg(t.bg_elevated)
                .border_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_col()
                .gap(t.s(16.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(t.s(10.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap(t.s(14.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(t.s(14.0))
                                        .child(if let Some(logo) = app.brand_logo.clone() {
                                            img(logo)
                                                .w(t.s(44.0))
                                                .h(t.s(44.0))
                                                .rounded(px(11.0))
                                                .object_fit(ObjectFit::Cover)
                                                .into_any_element()
                                        } else {
                                            div()
                                                .w(t.s(44.0))
                                                .h(t.s(44.0))
                                                .rounded(px(11.0))
                                                .bg(t.bg_surface)
                                                .border_1()
                                                .border_color(t.border_strong)
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_size(t.s(18.0))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(t.text_primary)
                                                .child("A")
                                                .into_any_element()
                                        })
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(2.0))
                                                .child(
                                                    div()
                                                        .text_size(t.s(16.0))
                                                        .font_weight(FontWeight::BOLD)
                                                        .text_color(t.text_primary)
                                                        .child("AetherPlayer GPUI"),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(t.s(12.0))
                                                        .text_color(t.text_secondary)
                                                        .child(format!(
                                                            "v{APP_VERSION} · Rust + GPUI 0.3.0 Direct3D 11"
                                                        )),
                                                ),
                                        ),
                                )
                                // Right-aligned quiet GitHub Releases update checker button
                                .child(
                                    div()
                                        .id("settings-check-updates-btn")
                                        .h(t.s(32.0))
                                        .px(t.s(14.0))
                                        .rounded(t.pill_radius())
                                        .bg(t.bg_surface)
                                        .border_1()
                                        .border_color(t.border_subtle)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(t.s(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(if update_busy {
                                            t.text_muted
                                        } else {
                                            t.text_primary
                                        })
                                        .when(!update_busy, |btn| {
                                            btn.cursor_pointer().hover(move |s| s.bg(hover_bg))
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if !this.update_check_busy {
                                                this.check_for_app_updates(cx);
                                            }
                                        }))
                                        .child(if update_busy {
                                            "Kontrol ediliyor..."
                                        } else {
                                            "Güncellemeleri Kontrol Et"
                                        }),
                                ),
                        )
                        // Clean inline update check outcome
                        .when_some(app.update_check_outcome.as_ref(), |col, outcome| {
                            col.child(match outcome {
                                UpdateCheckOutcome::UpToDate { .. } => div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(7.0))
                                    .child(
                                        div()
                                            .w(px(6.0))
                                            .h(px(6.0))
                                            .rounded_full()
                                            .bg(t.status_ok),
                                    )
                                    .child(
                                        div()
                                            .text_size(t.s(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.text_secondary)
                                            .child("Güncel"),
                                    )
                                    .into_any_element(),
                                UpdateCheckOutcome::UpdateAvailable(info) => {
                                    let dl_url = info.html_url.clone();
                                    let label = format!(
                                        "Yeni sürüm mevcut: {} · İndir →",
                                        info.tag_name
                                    );
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(7.0))
                                        .child(
                                            div()
                                                .w(px(6.0))
                                                .h(px(6.0))
                                                .rounded_full()
                                                .bg(accent),
                                        )
                                        .child(
                                            div()
                                                .id("settings-update-download-link")
                                                .text_size(t.s(12.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(t.text_primary)
                                                .cursor_pointer()
                                                .hover(move |s| s.text_color(accent).underline())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.open_release_download_url(
                                                        dl_url.clone(),
                                                        cx,
                                                    );
                                                }))
                                                .child(label),
                                        )
                                        .into_any_element()
                                }
                                UpdateCheckOutcome::Unavailable => div()
                                    .text_size(t.s(12.0))
                                    .text_color(t.text_muted)
                                    .child("Şu an kontrol edilemedi")
                                    .into_any_element(),
                            })
                        }),
                )
                .child(
                    div()
                        .pt(t.s(14.0))
                        .border_t_1()
                        .border_color(t.border_hairline)
                        .flex()
                        .flex_col()
                        .gap(t.s(10.0))
                        // libmpv engine row + fresh-PC inline setup helper when missing
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(t.s(7.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(t.s(12.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_col()
                                                .gap(px(2.0))
                                                .child(
                                                    div()
                                                        .text_size(t.s(12.5))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(t.text_primary)
                                                        .child("libmpv Video Motoru"),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(t.s(11.0))
                                                        .text_color(t.text_muted)
                                                        .truncate()
                                                        .child(mpv_path_label.to_string()),
                                                ),
                                        )
                                        .child(render_readiness_tag(mpv_ready, t)),
                                )
                                .when(!mpv_ready, |col| {
                                    col.child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(5.0))
                                            .child(
                                                div()
                                                    .text_size(t.s(11.5))
                                                    .text_color(t.text_muted)
                                                    .child("libmpv-2.dll dosyasını indirip aether-gpui.exe yanına kopyalayın veya Stremio kurun."),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_row()
                                                    .flex_wrap()
                                                    .items_center()
                                                    .gap(t.s(14.0))
                                                    .child(
                                                        div()
                                                            .id("settings-libmpv-download")
                                                            .text_size(t.s(11.5))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(t.text_primary)
                                                            .cursor_pointer()
                                                            .hover(move |s| {
                                                                s.text_color(accent).underline()
                                                            })
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.open_libmpv_download_page(
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child("libmpv İndir →"),
                                                    )
                                                    .child(
                                                        div()
                                                            .id("settings-libmpv-open-dir")
                                                            .text_size(t.s(11.5))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(t.text_secondary)
                                                            .cursor_pointer()
                                                            .hover(move |s| {
                                                                s.text_color(text_primary)
                                                                    .underline()
                                                            })
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.open_app_install_dir(cx);
                                                                },
                                                            ))
                                                            .child("Klasörü Aç"),
                                                    )
                                                    .child(
                                                        div()
                                                            .id("settings-libmpv-rescan")
                                                            .text_size(t.s(11.5))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(t.text_secondary)
                                                            .cursor_pointer()
                                                            .hover(move |s| {
                                                                s.text_color(text_primary)
                                                                    .underline()
                                                            })
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.refresh_libmpv_status(cx);
                                                                },
                                                            ))
                                                            .child("Yeniden Tara"),
                                                    ),
                                            ),
                                    )
                                }),
                        )
                        // FFmpeg engine row
                        .child(
                            div()
                                .pt(t.s(10.0))
                                .border_t_1()
                                .border_color(t.border_hairline)
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(t.s(12.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .text_size(t.s(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(t.text_primary)
                                                .child("FFmpeg Altyazı Çıkarıcı"),
                                        )
                                        .child(
                                            div()
                                                .text_size(t.s(11.0))
                                                .text_color(t.text_muted)
                                                .child(if ffmpeg_ready {
                                                    "Gömülü MKV/MP4 altyazı çıkarma ve AI çeviri köprüsü aktif"
                                                } else {
                                                    "Gömülü altyazı çıkarma için sistem PATH dizininde ffmpeg.exe aranır"
                                                }),
                                        ),
                                )
                                .child(render_readiness_tag(ffmpeg_ready, t)),
                        ),
                ),
        )
        // 2. Görsel Önbelleği (VRAM & Disk) Card
        .child(
            div()
                .p(t.s(20.0))
                .rounded(t.panel_radius())
                .bg(t.bg_elevated)
                .border_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_col()
                .gap(t.s(14.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(t.s(12.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(t.s(14.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_primary)
                                        .child("Görsel Önbelleği (VRAM & Disk)"),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(11.5))
                                        .text_color(t.text_muted)
                                        .child("Sınırlı LRU GPU poster atlası ve yerel disk afiş önbelleği"),
                                ),
                        )
                        .child(
                            div()
                                .id("settings-clear-image-cache")
                                .h(t.s(34.0))
                                .px(t.s(15.0))
                                .rounded(t.pill_radius())
                                .bg(t.bg_surface)
                                .border_1()
                                .border_color(t.border_strong)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(t.s(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_primary)
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.clear_all_image_caches(window, cx);
                                }))
                                .child("Önbelleği Temizle"),
                        ),
                )
                .child(
                    div()
                        .pt(t.s(12.0))
                        .border_t_1()
                        .border_color(t.border_hairline)
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap(t.s(28.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .text_size(t.s(11.0))
                                        .text_color(t.text_muted)
                                        .child("RAM / VRAM LRU"),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(13.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_primary)
                                        .child(ram_summary),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .text_size(t.s(11.0))
                                        .text_color(t.text_muted)
                                        .child("Disk Önbelleği"),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(13.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_primary)
                                        .child(disk_summary),
                                ),
                        ),
                )
                .when_some(app.cache_clear_msg.as_ref(), |el, msg| {
                    el.child(
                        div()
                            .text_size(t.s(11.5))
                            .text_color(t.text_secondary)
                            .child(msg.clone()),
                    )
                }),
        )
        // 3. Yedekleme ve Geri Yükleme (.json)
        .child(
            div()
                .p(t.s(20.0))
                .rounded(t.panel_radius())
                .bg(t.bg_elevated)
                .border_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_col()
                .gap(t.s(12.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(t.s(12.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .text_size(t.s(14.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_primary)
                                        .child("Yedekleme ve Geri Yükleme (.json)"),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(11.5))
                                        .text_color(t.text_muted)
                                        .child("Tema, ayarlar, kütüphane ve özel listeler dışa aktarılır (API ve hesap anahtarları asla dışa aktarılmaz)"),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(t.s(8.0))
                                .child(
                                    div()
                                        .id("settings-backup-export")
                                        .px(t.s(15.0))
                                        .py(t.s(8.0))
                                        .rounded(t.pill_radius())
                                        .bg(t.cta_bg)
                                        .text_color(t.cta_text)
                                        .text_size(t.s(12.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(cta_hover))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.export_backup(cx);
                                        }))
                                        .child("Yedeği Dışa Aktar"),
                                )
                                .child(
                                    div()
                                        .id("settings-backup-import")
                                        .px(t.s(15.0))
                                        .py(t.s(8.0))
                                        .rounded(t.pill_radius())
                                        .bg(t.bg_surface)
                                        .border_1()
                                        .border_color(t.border_subtle)
                                        .text_size(t.s(12.0))
                                        .text_color(t.text_primary)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.import_latest_backup(cx);
                                        }))
                                        .child("Son Yedeği İçe Aktar"),
                                ),
                        ),
                )
                .when_some(app.backup_status.as_ref(), |el, st| {
                    el.child(
                        div()
                            .text_size(t.s(11.5))
                            .text_color(t.text_secondary)
                            .child(st.clone()),
                    )
                }),
        )
        .into_any_element()
}

fn render_readiness_tag(ready: bool, t: &ThemeTokens) -> AnyElement {
    let fg = if ready { t.status_ok } else { t.status_warn };
    div()
        .flex_shrink_0()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(fg))
        .child(
            div()
                .text_size(t.s(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if ready {
                    t.text_secondary
                } else {
                    t.status_warn
                })
                .child(if ready { "Hazır" } else { "Bulunamadı" }),
        )
        .into_any_element()
}

fn render_ai_subtitle_settings_card(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let hover_bg = t.bg_surface_hover;
    let cta_hover = t.cta_bg_hover;
    let ai = &app.config.ai_sub;
    let provider = ai.provider;

    let model_focused = app.active_input == ActiveInput::AiModel;
    let key_focused = app.active_input == ActiveInput::AiApiKey;
    let url_focused = app.active_input == ActiveInput::AiBaseUrl;

    let show_api_key = provider != AiSubtitleProvider::Ollama;
    let show_base_url = matches!(
        provider,
        AiSubtitleProvider::Ollama
            | AiSubtitleProvider::OpenAiCompatible
            | AiSubtitleProvider::Auto
    );
    let show_ollama_chips = !app.ai_ollama_models.is_empty()
        && matches!(provider, AiSubtitleProvider::Ollama | AiSubtitleProvider::Auto);

    let masked_key: String = "*".repeat(ai.api_key.chars().count());
    let env_var_hint = ai.detected_env_var_label();
    let model_placeholder = if provider == AiSubtitleProvider::Auto {
        "Otomatik (seçilen motorun varsayılan modeli)".to_string()
    } else {
        format!("Varsayılan: {}", provider.default_model())
    };
    let url_placeholder = provider.default_base_url().to_string();
    let engine_badge = app.ai_subtitle_engine_badge();

    let provider_chip_label = |p: AiSubtitleProvider| -> &'static str {
        match p {
            AiSubtitleProvider::Auto => "Otomatik",
            AiSubtitleProvider::Ollama => "Ollama",
            AiSubtitleProvider::Gemini => "Gemini",
            AiSubtitleProvider::Groq => "Groq",
            AiSubtitleProvider::OpenRouter => "OpenRouter",
            AiSubtitleProvider::OpenAiCompatible => "OpenAI Uyumlu",
        }
    };

    div()
        .id("settings-ai-sub-card")
        .p(t.s(18.0))
        .rounded(t.panel_radius())
        .bg(t.bg_elevated)
        .border_1()
        .border_color(t.border_subtle)
        .flex()
        .flex_col()
        .gap(t.s(14.0))
        // Card header + active engine badge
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
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(t.s(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_primary)
                                .child("AI Altyazı Çevirisi"),
                        )
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .text_color(t.text_muted)
                                .child("İngilizce altyazıları sahne bağlamını koruyarak doğal sinema Türkçesine çevirir"),
                        ),
                )
                .child(
                    div()
                        .px(t.s(10.0))
                        .py(t.s(5.0))
                        .rounded(t.pill_radius())
                        .bg(t.bg_surface)
                        .border_1()
                        .border_color(t.border_subtle)
                        .text_size(t.s(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text_secondary)
                        .child(format!("Etkin: {engine_badge}")),
                ),
        )
        // Row 1: Sağlayıcı segmented selector
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(t.s(12.0))
                .child(
                    div()
                        .text_size(t.s(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text_primary)
                        .child("Sağlayıcı"),
                )
                .child(
                    div()
                        .p(px(3.0))
                        .rounded(px(10.0))
                        .bg(t.bg_base)
                        .border_1()
                        .border_color(t.border_hairline)
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(3.0))
                        .children(AiSubtitleProvider::ALL.iter().map(|&prov| {
                            let active = provider == prov;
                            div()
                                .id(SharedString::from(format!("settings-ai-prov-{prov:?}")))
                                .h(t.s(30.0))
                                .px(t.s(11.0))
                                .rounded(px(7.0))
                                .bg(if active {
                                    t.cta_bg
                                } else {
                                    gpui::rgba(0x00000000)
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(t.s(11.5))
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if active {
                                    t.cta_text
                                } else {
                                    t.text_secondary
                                })
                                .cursor_pointer()
                                .hover(move |s| if active { s } else { s.bg(hover_bg) })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.update_config(
                                        |c| {
                                            let prev_default = c.ai_sub.provider.default_model();
                                            c.ai_sub.provider = prov;
                                            if !prev_default.is_empty()
                                                && c.ai_sub.model.trim() == prev_default
                                            {
                                                c.ai_sub.model.clear();
                                            }
                                        },
                                        cx,
                                    );
                                    this.ai_sub_needs_setup = false;
                                    this.ai_test_status = None;
                                    cx.notify();
                                }))
                                .child(provider_chip_label(prov))
                        })),
                ),
        )
        // Row 2: Model + API Anahtarı inputs
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(t.s(12.0))
                // Model input column
                .child(
                    div()
                        .flex_1()
                        .min_w(t.s(260.0))
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_secondary)
                                .child("Model"),
                        )
                        .child(
                            div()
                                .id("settings-ai-model-input")
                                .h(t.s(36.0))
                                .px(t.s(12.0))
                                .rounded(t.button_radius())
                                .bg(t.bg_base)
                                .border_1()
                                .border_color(if model_focused {
                                    t.border_focus
                                } else {
                                    t.border_subtle
                                })
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.focus_input(ActiveInput::AiModel, window, cx);
                                }))
                                .child(
                                    div()
                                        .text_size(t.s(12.0))
                                        .text_color(if ai.model.is_empty() {
                                            t.text_muted
                                        } else {
                                            t.text_primary
                                        })
                                        .truncate()
                                        .child(if ai.model.is_empty() {
                                            if model_focused {
                                                "|".to_string()
                                            } else {
                                                model_placeholder
                                            }
                                        } else if model_focused {
                                            format!("{}|", ai.model)
                                        } else {
                                            ai.model.clone()
                                        }),
                                ),
                        ),
                )
                // API Anahtarı masked input column (hidden for local Ollama)
                .when(show_api_key, |row| {
                    row.child(
                        div()
                            .flex_1()
                            .min_w(t.s(260.0))
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(t.s(8.0))
                                    .child(
                                        div()
                                            .text_size(t.s(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.text_secondary)
                                            .child("API Anahtarı"),
                                    )
                                    .when_some(
                                        env_var_hint.filter(|_| ai.api_key.is_empty()),
                                        |el, env_name| {
                                            el.child(
                                                div()
                                                    .text_size(t.s(10.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(t.status_ok)
                                                    .child(format!(
                                                        "Ortam değişkeninden algılandı ({env_name})"
                                                    )),
                                            )
                                        },
                                    ),
                            )
                            .child(
                                div()
                                    .id("settings-ai-apikey-input")
                                    .h(t.s(36.0))
                                    .px(t.s(12.0))
                                    .rounded(t.button_radius())
                                    .bg(t.bg_base)
                                    .border_1()
                                    .border_color(if key_focused {
                                        t.border_focus
                                    } else {
                                        t.border_subtle
                                    })
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.focus_input(ActiveInput::AiApiKey, window, cx);
                                    }))
                                    .child(
                                        div()
                                            .text_size(t.s(12.0))
                                            .text_color(if ai.api_key.is_empty() {
                                                t.text_muted
                                            } else {
                                                t.text_primary
                                            })
                                            .truncate()
                                            .child(if ai.api_key.is_empty() {
                                                if key_focused {
                                                    "|".to_string()
                                                } else if env_var_hint.is_some() {
                                                    "Ortam değişkeninden algılandı (özel anahtar için yazın)"
                                                        .to_string()
                                                } else {
                                                    "API anahtarını yapıştırın (Ctrl+V)..."
                                                        .to_string()
                                                }
                                            } else if key_focused {
                                                format!("{masked_key}|")
                                            } else {
                                                masked_key
                                            }),
                                    ),
                            ),
                    )
                }),
        )
        // Quick-pick installed Ollama models when scanned
        .when(show_ollama_chips, |el| {
            el.child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(t.s(6.0))
                    .child(
                        div()
                            .text_size(t.s(11.0))
                            .text_color(t.text_muted)
                            .child("Yerel modeller:"),
                    )
                    .children(app.ai_ollama_models.iter().take(10).enumerate().map(
                        |(idx, model_name)| {
                            let selected = ai.model.trim() == model_name;
                            let pick = model_name.clone();
                            div()
                                .id(SharedString::from(format!("settings-ollama-model-{idx}")))
                                .px(t.s(10.0))
                                .py(px(4.0))
                                .rounded(t.pill_radius())
                                .bg(if selected { t.cta_bg } else { t.bg_surface })
                                .border_1()
                                .border_color(if selected {
                                    t.cta_bg
                                } else {
                                    t.border_subtle
                                })
                                .text_size(t.s(11.0))
                                .font_weight(if selected {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if selected {
                                    t.cta_text
                                } else {
                                    t.text_primary
                                })
                                .cursor_pointer()
                                .hover(move |s| if selected { s } else { s.bg(hover_bg) })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let chosen = pick.clone();
                                    this.update_config(|c| c.ai_sub.model = chosen, cx);
                                    this.ai_sub_needs_setup = false;
                                    this.ai_test_status = None;
                                    cx.notify();
                                }))
                                .child(model_name.clone())
                        },
                    )),
            )
        })
        // Row 3: Sunucu URL + Ollama Modellerini Tara (shown for Ollama / OpenAI Compatible / Auto)
        .when(show_base_url, |el| {
            el.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        div()
                            .text_size(t.s(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_secondary)
                            .child("Sunucu URL"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap(t.s(8.0))
                            .child(
                                div()
                                    .id("settings-ai-baseurl-input")
                                    .flex_1()
                                    .min_w(t.s(260.0))
                                    .h(t.s(36.0))
                                    .px(t.s(12.0))
                                    .rounded(t.button_radius())
                                    .bg(t.bg_base)
                                    .border_1()
                                    .border_color(if url_focused {
                                        t.border_focus
                                    } else {
                                        t.border_subtle
                                    })
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.focus_input(ActiveInput::AiBaseUrl, window, cx);
                                    }))
                                    .child(
                                        div()
                                            .text_size(t.s(12.0))
                                            .text_color(if ai.base_url.is_empty() {
                                                t.text_muted
                                            } else {
                                                t.text_primary
                                            })
                                            .truncate()
                                            .child(if ai.base_url.is_empty() {
                                                if url_focused {
                                                    "|".to_string()
                                                } else {
                                                    url_placeholder
                                                }
                                            } else if url_focused {
                                                format!("{}|", ai.base_url)
                                            } else {
                                                ai.base_url.clone()
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .id("settings-ai-scan-ollama")
                                    .h(t.s(36.0))
                                    .px(t.s(14.0))
                                    .rounded(t.pill_radius())
                                    .bg(t.bg_surface)
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(t.s(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_primary)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.detect_ollama_models_action(cx);
                                    }))
                                    .child(if app.ai_ollama_scanning {
                                        "Taranıyor..."
                                    } else {
                                        "Ollama Modellerini Tara"
                                    }),
                            ),
                    ),
            )
        })
        // Row 4: Çeviri Tonu segmented pills
        .child(
            div()
                .pt(t.s(10.0))
                .border_t_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(t.s(12.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(t.s(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_primary)
                                .child("Çeviri Tonu"),
                        )
                        .child(
                            div()
                                .text_size(t.s(11.0))
                                .text_color(t.text_muted)
                                .child("Deyim, argo ve sinema diyalog üslubu tercihi"),
                        ),
                )
                .child(
                    div()
                        .p(px(3.0))
                        .rounded(px(10.0))
                        .bg(t.bg_base)
                        .border_1()
                        .border_color(t.border_hairline)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(3.0))
                        .children(AiSubtitleTone::ALL.iter().map(|&tone| {
                            let active = ai.tone == tone;
                            div()
                                .id(SharedString::from(format!("settings-ai-tone-{}", tone.id_str())))
                                .h(t.s(30.0))
                                .px(t.s(12.0))
                                .rounded(px(7.0))
                                .bg(if active {
                                    t.cta_bg
                                } else {
                                    gpui::rgba(0x00000000)
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(t.s(11.5))
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if active {
                                    t.cta_text
                                } else {
                                    t.text_secondary
                                })
                                .cursor_pointer()
                                .hover(move |s| if active { s } else { s.bg(hover_bg) })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.update_config(|c| c.ai_sub.tone = tone, cx);
                                }))
                                .child(tone.label_tr())
                        })),
                ),
        )
        // Row 5: Test connection CTA + inline status + 1-line helper hint
        .child(
            div()
                .pt(t.s(10.0))
                .border_t_1()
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
                        .gap(t.s(12.0))
                        .child(
                            div()
                                .id("settings-ai-test-btn")
                                .px(t.s(16.0))
                                .py(t.s(8.0))
                                .rounded(t.pill_radius())
                                .bg(t.cta_bg)
                                .text_color(t.cta_text)
                                .text_size(t.s(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .hover(move |s| s.bg(cta_hover))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.test_ai_subtitle_connection(cx);
                                }))
                                .child(if app.ai_test_busy {
                                    "Test Ediliyor..."
                                } else {
                                    "AI Bağlantısını Test Et"
                                }),
                        )
                        .when_some(app.ai_test_status.as_ref(), |row, (ok, msg)| {
                            row.child(
                                div()
                                    .flex_1()
                                    .min_w(t.s(220.0))
                                    .text_size(t.s(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if *ok { t.status_ok } else { t.status_err })
                                    .child(msg.clone()),
                            )
                        }),
                )
                .child(
                    div()
                        .text_size(t.s(11.0))
                        .text_color(t.text_muted)
                        .child("Ücretsiz yerel AI (Ollama) veya Gemini / Groq / OpenRouter anahtarı ile bağlam korumalı sinema çevirisi."),
                ),
        )
        .into_any_element()
}

fn render_toggle_row(
    id: &'static str,
    title: &'static str,
    desc: &'static str,
    enabled: bool,
    top_divider: bool,
    t: &ThemeTokens,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let hover_bg = t.bg_surface_hover;
    div()
        .when(top_divider, |el| {
            el.pt(px(2.0)).border_t_1().border_color(t.border_hairline)
        })
        .child(
            div()
                .id(SharedString::from(id))
                .px(t.s(8.0))
                .py(t.s(10.0))
                .rounded(px(8.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(t.s(14.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_click(on_click)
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
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_primary)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .text_color(t.text_muted)
                                .child(desc),
                        ),
                )
                // Minimal Apple pill switch with quiet Açık / Kapalı status label
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(8.0))
                        .child(
                            div()
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if enabled {
                                    t.text_secondary
                                } else {
                                    t.text_muted
                                })
                                .child(if enabled { "Açık" } else { "Kapalı" }),
                        )
                        .child(
                            div()
                                .w(px(40.0))
                                .h(px(22.0))
                                .p(px(2.0))
                                .rounded_full()
                                .bg(if enabled { t.cta_bg } else { t.bg_base })
                                .border_1()
                                .border_color(if enabled {
                                    t.cta_bg
                                } else {
                                    t.border_strong
                                })
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_end()
                                .when(!enabled, |el| el.justify_start())
                                .child(
                                    div()
                                        .w(px(16.0))
                                        .h(px(16.0))
                                        .rounded_full()
                                        .bg(if enabled { t.cta_text } else { t.text_muted }),
                                ),
                        ),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{format_disk_cache_summary, format_ram_cache_summary, settings_tab_slug};
    use crate::app::SettingsTab;
    use std::path::PathBuf;

    #[test]
    fn settings_cache_summaries_format_cleanly() {
        assert_eq!(format_ram_cache_summary(42), "42 / 260 poster");
        assert_eq!(format_disk_cache_summary(None), "Hesaplanıyor...");
        let stats = crate::DiskImageCacheStats {
            file_count: 18,
            total_bytes: 5 * 1024 * 1024 + 512 * 1024,
            dir: PathBuf::from("cache"),
        };
        assert_eq!(format_disk_cache_summary(Some(&stats)), "18 dosya · 5.5 MB");
    }

    #[test]
    fn settings_tab_slugs_cover_all_four_tabs() {
        assert_eq!(SettingsTab::ALL.len(), 4);
        assert_eq!(settings_tab_slug(SettingsTab::Appearance), "appearance");
        assert_eq!(settings_tab_slug(SettingsTab::PlaybackGpu), "playback");
        assert_eq!(settings_tab_slug(SettingsTab::AiSubtitles), "ai");
        assert_eq!(settings_tab_slug(SettingsTab::BackupSystem), "backup");
    }
}
