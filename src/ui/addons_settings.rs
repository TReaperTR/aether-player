use gpui::{
    div, img, prelude::*, px, rgba, AnyElement, Context, FontWeight, MouseButton, ObjectFit,
    ScrollEvent, SharedString,
};

use crate::api::stremio::{extract_url_host, AddonHealthStatus};
use crate::app::{ActiveInput, AetherApp, SettingsTab};
use crate::core::config::{
    AiSubtitleProvider, AiSubtitleTone, HoverDelayMode, LocalAiModelPreset, PreferredLang,
    StreamProfile, SubtitleStylePreset, ThemeId, UiScale,
};
use crate::core::updater::{UpdateCheckOutcome, APP_VERSION};
use crate::ui::image_cache::DEFAULT_MAX_IMAGES;
use crate::ui::theme::ThemeTokens;
use crate::ui::{
    format_relative_time_tr, icon_check, icon_plus, render_pro_text_input, render_text_tab,
    ProTextInputSpec,
};

// ============================================================================
// EKLENTİLER (ADDONS + HEALTH SCANNER + STREMIO LOGIN)
// ============================================================================

pub fn render_addons(app: &AetherApp, t: &ThemeTokens, cx: &mut Context<AetherApp>) -> AnyElement {
    let hover_control = t.bg_control_hover;
    let hover_border = t.border_strong;
    let hover_row = rgba(0xffffff06);
    let hover_surface = t.bg_surface_hover;
    let status_err = t.status_err;

    let total_addons = app.session.addons.len();
    let enabled_addons = app.session.addons.iter().filter(|a| a.enabled).count();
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
                "Çevrimiçi · v{} · {} ms",
                h.server_version.as_deref().unwrap_or("?"),
                h.latency_ms,
            ),
            Some(_) => "Çevrimdışı · Başlat".to_string(),
            None => "Kontrol ediliyor...".to_string(),
        }
    };
    let server_online = app.server_health.as_ref().map(|h| h.online).unwrap_or(false);

    let visible_addons: Vec<(usize, &crate::api::stremio::InstalledAddon)> = app
        .session
        .addons
        .iter()
        .enumerate()
        .filter(|(_, addon)| {
            if !app.health_only_errors {
                return true;
            }
            app.health_results
                .iter()
                .find(|r| r.transport_url.eq_ignore_ascii_case(&addon.transport_url))
                .map(|h| h.status == AddonHealthStatus::Error)
                .unwrap_or(false)
        })
        .collect();

    div()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        // 1. Fixed Minimal Header Bar (22px Bold matching Takvim & Ayarlar)
        .child(
            div()
                .flex_shrink_0()
                .w_full()
                .px(t.s(28.0))
                .pt(t.s(20.0))
                .pb(t.s(14.0))
                .border_b_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(t.s(16.0))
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
                                .child("Eklentiler"),
                        )
                        .child(
                            div()
                                .text_size(t.s(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_muted)
                                .truncate()
                                .child(format!("{enabled_addons} / {total_addons} aktif")),
                        ),
                )
                // Quiet monochrome Streaming Server status control
                .child(
                    div()
                        .id("addons-refresh-server")
                        .flex_shrink_0()
                        .h(t.s(30.0))
                        .px(t.s(11.0))
                        .rounded(px(8.0))
                        .bg(t.bg_control)
                        .border_1()
                        .border_color(t.border_hairline)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(7.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_control).border_color(hover_border))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.ensure_streaming_server_ready_interactive(cx);
                        }))
                        .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(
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
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_secondary)
                                .child(format!("Streaming Server: {server_summary}")),
                        ),
                ),
        )
        // 2. Slim 52px Stremio Account Hairline Bar (ZERO duplicated password form!)
        .child(render_addons_stremio_account_bar(app, t, cx))
        // 3. Smooth-scrolling body: 44px Custom Addon Bar + Quiet Health Bar + Flat Hairline Addon List
        .child(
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
                        .pt(t.s(18.0))
                        .pb(t.s(56.0))
                        .flex()
                        .flex_col()
                        .gap(t.s(14.0))
                        // Slim 44px Single-Row "Özel Eklenti Ekle" Bar
                        .child(render_addons_custom_url_bar(app, t, cx))
                        // Quiet Monochrome Health Summary & Filter Toolbar (ZERO oval pill soup!)
                        .child(
                            div()
                                .w_full()
                                .min_h(t.s(44.0))
                                .py(t.s(8.0))
                                .border_b_1()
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
                                        .flex_row()
                                        .flex_wrap()
                                        .items_center()
                                        .gap(t.s(14.0))
                                        .child(
                                            div()
                                                .id("addons-run-health-scan")
                                                .h(t.s(30.0))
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
                                                .text_color(if app.health_scanning {
                                                    t.text_muted
                                                } else {
                                                    t.text_primary
                                                })
                                                .cursor_pointer()
                                                .hover(move |s| {
                                                    s.bg(hover_control).border_color(hover_border)
                                                })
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
                                                .child(render_health_dot_counter(
                                                    "Sağlıklı",
                                                    ok_count,
                                                    t.status_ok,
                                                    t,
                                                ))
                                                .child(
                                                    div()
                                                        .text_size(t.s(12.0))
                                                        .text_color(t.text_muted)
                                                        .child("·"),
                                                )
                                                .child(render_health_dot_counter(
                                                    "Yavaş",
                                                    slow_count,
                                                    t.status_warn,
                                                    t,
                                                ))
                                                .child(
                                                    div()
                                                        .text_size(t.s(12.0))
                                                        .text_color(t.text_muted)
                                                        .child("·"),
                                                )
                                                .child(render_health_dot_counter(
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
                                        .h(t.s(30.0))
                                        .px(t.s(11.0))
                                        .rounded(px(8.0))
                                        .bg(if app.health_only_errors {
                                            rgba(0xffffff14)
                                        } else {
                                            t.bg_control
                                        })
                                        .border_1()
                                        .border_color(if app.health_only_errors {
                                            t.border_strong
                                        } else {
                                            t.border_hairline
                                        })
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .text_size(t.s(12.0))
                                        .font_weight(if app.health_only_errors {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        })
                                        .text_color(if app.health_only_errors {
                                            t.text_primary
                                        } else {
                                            t.text_secondary
                                        })
                                        .cursor_pointer()
                                        .hover(move |s| {
                                            s.bg(hover_control).border_color(hover_border)
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.health_only_errors = !this.health_only_errors;
                                            cx.notify();
                                        }))
                                        .when(app.health_only_errors, |btn| {
                                            btn.child(icon_check(t.s(11.0), t.cta_bg))
                                        })
                                        .child("Sadece Hatalılar"),
                                ),
                        )
                        // Clean Hairline-Divided Flat Addon Rows
                        .child(if visible_addons.is_empty() {
                            div()
                                .w_full()
                                .py(t.s(44.0))
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(t.s(8.0))
                                .child(
                                    div()
                                        .text_size(t.s(14.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_primary)
                                        .child(if app.health_only_errors {
                                            "Hatalı eklenti bulunamadı"
                                        } else {
                                            "Kurulu eklenti yok"
                                        }),
                                )
                                .when(app.health_only_errors, |col| {
                                    col.child(
                                        div()
                                            .id("addons-clear-error-filter")
                                            .h(t.s(30.0))
                                            .px(t.s(12.0))
                                            .rounded(px(8.0))
                                            .bg(t.bg_control)
                                            .border_1()
                                            .border_color(t.border_hairline)
                                            .flex()
                                            .items_center()
                                            .text_size(t.s(12.0))
                                            .text_color(t.text_secondary)
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(hover_control))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.health_only_errors = false;
                                                cx.notify();
                                            }))
                                            .child("Tüm Eklentileri Göster"),
                                    )
                                })
                                .into_any_element()
                        } else {
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .children(visible_addons.into_iter().map(|(idx, addon)| {
                                    let health = app.health_results.iter().find(|r| {
                                        r.transport_url.eq_ignore_ascii_case(&addon.transport_url)
                                    });
                                    let url_toggle = addon.transport_url.clone();
                                    let url_remove = addon.transport_url.clone();
                                    let host = extract_url_host(&addon.transport_url);
                                    let enabled = addon.enabled;
                                    let is_debrid = addon.is_debrid_addon();
                                    let has_debrid = app.config.has_debrid;

                                    let dot_color = match health.map(|h| h.status) {
                                        Some(AddonHealthStatus::Healthy) => t.status_ok,
                                        Some(AddonHealthStatus::Slow) => t.status_warn,
                                        Some(AddonHealthStatus::Error) => t.status_err,
                                        None => {
                                            if enabled {
                                                rgba(0xffffff38)
                                            } else {
                                                rgba(0xffffff18)
                                            }
                                        }
                                    };

                                    let mut summary_parts: Vec<String> = Vec::new();
                                    if !addon.version.is_empty() {
                                        summary_parts.push(format!("v{}", addon.version));
                                    }
                                    if addon.official {
                                        summary_parts.push("Resmi".to_string());
                                    }
                                    if is_debrid {
                                        summary_parts.push(if has_debrid {
                                            "Debrid".to_string()
                                        } else {
                                            "Debrid (Pasif)".to_string()
                                        });
                                    }
                                    if !host.is_empty() {
                                        summary_parts.push(host);
                                    }
                                    if !addon.resources.is_empty() {
                                        summary_parts.push(addon.resources.join(", "));
                                    }
                                    if let Some(h) = health {
                                        match h.status {
                                            AddonHealthStatus::Healthy => {
                                                summary_parts.push(format!("{} ms", h.latency_ms));
                                            }
                                            AddonHealthStatus::Slow => {
                                                summary_parts
                                                    .push(format!("{} ms · Yavaş", h.latency_ms));
                                            }
                                            AddonHealthStatus::Error => {
                                                summary_parts.push(format!(
                                                    "Hatalı ({})",
                                                    h.reason_tr
                                                ));
                                            }
                                        }
                                    }
                                    let summary_line = summary_parts.join(" · ");
                                    let error_diag = health
                                        .filter(|h| h.status == AddonHealthStatus::Error)
                                        .map(|h| h.diagnostic.clone())
                                        .filter(|d| !d.is_empty());

                                    div()
                                        .id(SharedString::from(format!("addon-row-{idx}")))
                                        .w_full()
                                        .px(t.s(8.0))
                                        .py(t.s(12.0))
                                        .border_b_1()
                                        .border_color(t.border_hairline)
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(t.s(16.0))
                                        .hover(move |s| s.bg(hover_row))
                                        // Left: crisp 6px health dot + Addon Name + single-line muted summary
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(t.s(12.0))
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .w(px(6.0))
                                                        .h(px(6.0))
                                                        .rounded_full()
                                                        .bg(dot_color),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .flex()
                                                        .flex_col()
                                                        .gap(px(2.5))
                                                        .child(
                                                            div()
                                                                .text_size(t.s(13.5))
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(if enabled {
                                                                    t.text_primary
                                                                } else {
                                                                    t.text_muted
                                                                })
                                                                .truncate()
                                                                .child(addon.name.clone()),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_size(t.s(11.5))
                                                                .text_color(t.text_muted)
                                                                .truncate()
                                                                .child(summary_line),
                                                        )
                                                        .when_some(error_diag, |col, diag| {
                                                            col.child(
                                                                div()
                                                                    .text_size(t.s(11.0))
                                                                    .text_color(t.status_err)
                                                                    .truncate()
                                                                    .child(diag),
                                                            )
                                                        }),
                                                ),
                                        )
                                        // Right: quiet toggle switch + aligned muted "Kaldır" slot
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(t.s(12.0))
                                                .child(
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "addon-toggle-{idx}"
                                                        )))
                                                        .w(px(36.0))
                                                        .h(px(20.0))
                                                        .p(px(2.0))
                                                        .rounded_full()
                                                        .bg(if enabled {
                                                            t.cta_bg
                                                        } else {
                                                            rgba(0xffffff1a)
                                                        })
                                                        .border_1()
                                                        .border_color(if enabled {
                                                            t.cta_bg
                                                        } else {
                                                            t.border_subtle
                                                        })
                                                        .flex()
                                                        .flex_row()
                                                        .items_center()
                                                        .justify_end()
                                                        .when(!enabled, |sw| sw.justify_start())
                                                        .cursor_pointer()
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.toggle_addon_enabled(
                                                                    url_toggle.clone(),
                                                                    cx,
                                                                );
                                                            },
                                                        ))
                                                        .child(
                                                            div()
                                                                .w(px(14.0))
                                                                .h(px(14.0))
                                                                .rounded_full()
                                                                .bg(if enabled {
                                                                    t.cta_text
                                                                } else {
                                                                    t.text_muted
                                                                }),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .w(t.s(54.0))
                                                        .flex()
                                                        .justify_end()
                                                        .when(!addon.official, |slot| {
                                                            slot.child(
                                                                div()
                                                                    .id(SharedString::from(
                                                                        format!("addon-del-{idx}"),
                                                                    ))
                                                                    .h(t.s(26.0))
                                                                    .px(t.s(8.0))
                                                                    .rounded(px(6.0))
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_center()
                                                                    .text_size(t.s(11.5))
                                                                    .font_weight(FontWeight::MEDIUM)
                                                                    .text_color(t.text_muted)
                                                                    .cursor_pointer()
                                                                    .hover(move |s| {
                                                                        s.bg(hover_surface)
                                                                            .text_color(status_err)
                                                                    })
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
                                }))
                                .into_any_element()
                        }),
                ),
        )
        .into_any_element()
}

/// Slim 52px Single-Row Stremio Account Hairline Bar for `Eklentiler` (matches `Library` parity,
/// reuses global `open_stremio_email_modal`, and NEVER exposes raw email!).
fn render_addons_stremio_account_bar(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let cta_hover = t.cta_bg_hover;
    let control_hover = t.bg_control_hover;
    let text_primary = t.text_primary;

    if app.session.is_authenticated() {
        let lib_counts = app.library_counts();
        let lib_count = if lib_counts.stremio_library > 0 {
            lib_counts.stremio_library
        } else {
            lib_counts.all
        };
        let addon_count = app.session.addons.len();
        let last_sync_str = app
            .config
            .last_stremio_sync
            .map(format_relative_time_tr)
            .unwrap_or_else(|| "Henüz eşitlenmedi".to_string());

        return div()
            .flex_shrink_0()
            .w_full()
            .h(t.s(52.0))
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
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(t.status_ok))
                    .child(
                        div()
                            .text_size(t.s(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_primary)
                            .truncate()
                            .child(app.session.display_username()),
                    )
                    .child(
                        div()
                            .text_size(t.s(12.0))
                            .text_color(t.text_muted)
                            .truncate()
                            .child(format!(
                                "· {addon_count} eklenti · {lib_count} kütüphane · {last_sync_str}"
                            )),
                    )
                    .when_some(app.login_message.as_ref(), |row, msg| {
                        row.child(
                            div()
                                .text_size(t.s(11.5))
                                .text_color(t.text_secondary)
                                .truncate()
                                .child(format!("· {msg}")),
                        )
                    }),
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
                            .id("stremio-sync-btn")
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
                    )
                    .child(
                        div()
                            .id("stremio-logout-btn")
                            .h(t.s(30.0))
                            .px(t.s(11.0))
                            .rounded(px(8.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(t.s(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_muted)
                            .cursor_pointer()
                            .hover(move |s| s.bg(control_hover).text_color(text_primary))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.logout_stremio(cx);
                            }))
                            .child("Çıkış"),
                    ),
            )
            .into_any_element();
    }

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
                            .id("addons-link-open-browser")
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
                            .id("addons-link-copy-code")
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
                            .id("addons-link-cancel")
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

    let guest_status_hint = app
        .link_status_msg
        .as_deref()
        .or(app.login_message.as_deref());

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
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(9.0))
                .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(t.accent))
                .child(
                    div()
                        .text_size(t.s(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text_primary)
                        .truncate()
                        .child("Stremio hesabı bağlı değil"),
                )
                .child(
                    div()
                        .text_size(t.s(12.0))
                        .text_color(t.text_muted)
                        .truncate()
                        .child(match guest_status_hint {
                            Some(msg) => format!("· {msg}"),
                            None => "· Eklentilerini ve bulut kütüphaneni eşitle".to_string(),
                        }),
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
                        .id("stremio-addons-link-btn")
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
                        .id("stremio-addons-email-btn")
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

/// Slim 44px Single-Row "Özel Eklenti Ekle" Bar with shared `render_pro_text_input` + inline `Kur` button.
fn render_addons_custom_url_bar(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let url_focused = app.active_input == ActiveInput::CustomAddonUrl;
    let has_url = !app.custom_addon_url.trim().is_empty();
    let cta_hover = t.cta_bg_hover;
    let control_hover = t.bg_control_hover;

    let input_bar = render_pro_text_input(
        ProTextInputSpec::new(
            "custom-addon-url-input",
            ActiveInput::CustomAddonUrl,
            &app.custom_addon_url,
            "manifest.json veya stremio:// bağlantısı yapıştır...",
            app,
            t,
        )
        .height(t.s(44.0))
        .radius(px(10.0))
        .font_size(t.s(13.0))
        .px_pad(t.s(12.0))
        .bg(t.bg_control)
        .bg_focused(t.bg_elevated)
        .border(t.border_hairline)
        .leading_icon(icon_plus(
            t.s(13.0),
            if url_focused {
                t.text_primary
            } else {
                t.text_muted
            },
        ))
        .show_clear_button(true),
        t,
        cx,
    )
    .flex_1()
    .min_w_0()
    .pr(t.s(7.0))
    .child(
        div()
            .id("custom-addon-install-btn")
            .flex_shrink_0()
            .h(t.s(30.0))
            .px(t.s(14.0))
            .rounded(px(7.0))
            .bg(if has_url && !app.addon_install_busy {
                t.cta_bg
            } else {
                t.bg_surface
            })
            .border_1()
            .border_color(if has_url && !app.addon_install_busy {
                t.cta_bg
            } else {
                t.border_hairline
            })
            .flex()
            .items_center()
            .justify_center()
            .text_size(t.s(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if has_url && !app.addon_install_busy {
                t.cta_text
            } else {
                t.text_secondary
            })
            .cursor_pointer()
            .hover(move |s| {
                if has_url {
                    s.bg(cta_hover)
                } else {
                    s.bg(control_hover)
                }
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.install_custom_addon(cx);
                }),
            )
            .child(if app.addon_install_busy {
                "Kuruluyor..."
            } else {
                "Kur"
            }),
    );

    div()
        .w_full()
        .h(t.s(44.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(t.s(12.0))
        .child(
            div()
                .flex_shrink_0()
                .text_size(t.s(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text_secondary)
                .child("Özel Eklenti Ekle"),
        )
        .child(input_bar)
        .into_any_element()
}

/// Quiet monochrome inline semantic dot counter (ZERO oval pill borders or backgrounds).
fn render_health_dot_counter(
    label: &str,
    count: usize,
    dot_color: gpui::Rgba,
    t: &ThemeTokens,
) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(dot_color))
        .child(
            div()
                .text_size(t.s(12.0))
                .font_weight(if count > 0 {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if count > 0 {
                    t.text_secondary
                } else {
                    t.text_muted
                })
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
                                .text_size(t.s(22.0))
                                .line_height(t.s(26.0))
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
        // 2. Ön İzleme ve Pencere (Unified Hover Trailer Preview + Delay Selector + Start Maximized)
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
                        .text_size(t.s(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_primary)
                        .child("Ön İzleme ve Pencere"),
                )
                .child(render_toggle_row(
                    "tog-hover-trailer",
                    "Üzerine Gelince Büyük Ekranda Fragman",
                    "Poster, Ana Sayfa vitrini veya Önizleme afişi üzerinde bekleyince canlı fragmanı sessizce başlatır",
                    app.config.hover_trailer_preview,
                    false,
                    t,
                    cx.listener(|this, _, _, cx| {
                        this.toggle_hover_trailer_preview(cx);
                    }),
                ))
                .child(
                    div()
                        .pt(t.s(12.0))
                        .pb(t.s(4.0))
                        .px(t.s(8.0))
                        .border_t_1()
                        .border_color(t.border_hairline)
                        .opacity(if app.config.hover_trailer_preview {
                            1.0
                        } else {
                            0.55
                        })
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
                                        .text_size(t.s(13.0))
                                        .font_weight(FontWeight::MEDIUM)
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
                                            this.update_config(
                                                |c| {
                                                    c.hover_delay_mode = mode;
                                                    if mode != HoverDelayMode::ManualOnly {
                                                        c.hover_trailer_preview = true;
                                                    }
                                                },
                                                cx,
                                            );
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
                        .child("Oynatma, Ses, Altyazı ve GPU Shader"),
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
                    "İlk kaynak yanıt vermez veya donarsa en iyi 5 kaynağa kadar otomatik geçiş yapar; tümü başarısız olursa tek tıkla Kaynak ve Bölüm Kurtarma ekranını açar",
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
                    "tog-night-mode-audio",
                    "Gece Modu Ses (Dengeli Dinamik)",
                    "Yüksek patlama ve efekt seslerini dengeler, konuşma diyaloglarını gece izleme için belirginleştirir; açık oynatıcıya anında uygulanır",
                    app.config.night_mode_audio,
                    true,
                    t,
                    cx.listener(|this, _, _, cx| {
                        this.mpv_toggle_night_mode_audio(cx);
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
                    "X-Ray Oyuncu ve Sahne Bilgisi",
                    "Videoyu duraklattığınızda 2 sn sonra oyuncu kadrosu, bölüm özeti ve canlı görüntü/kodek bilgilerini otomatik gösterir (X tuşuyla her zaman açılabilir)",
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
                ))
                .child(render_toggle_row(
                    "tog-auto-skip-intro",
                    "Jeneriği Otomatik Atla",
                    "Tespit edilen açılış jeneriği ve özet bölümlerini düğmeye basmadan otomatik olarak atlar",
                    app.config.auto_skip_intro,
                    true,
                    t,
                    cx.listener(|this, _, _, cx| {
                        this.update_config(
                            |c| {
                                c.auto_skip_intro = !c.auto_skip_intro;
                                if c.auto_skip_intro {
                                    c.skip_intro_enabled = true;
                                }
                            },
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
        // Primary Zero-Config Free AI Card + Collapsible Optional Model & API Key Card
        .child(render_ai_subtitle_settings_card(app, t, cx))
        .child(render_ai_advanced_optional_card(app, t, cx))
        .into_any_element()
}

fn render_settings_backup_system_tab(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let hover_bg = t.bg_surface_hover;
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
        // 3. Veri Güvencesi & Kalıcı Yedek (3-Layer Zero-Data-Loss Vault)
        .child(render_data_durability_card(app, t, cx))
        .into_any_element()
}

fn render_data_durability_card(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let hover_bg = t.bg_surface_hover;
    let cta_hover = t.cta_bg_hover;
    let is_authed = app.session.is_authenticated();
    let push_busy = app.cloud_push_busy;
    let pending_count = app.pending_cloud_push_ids.len();
    let snap_count = app.portable_backup_snapshot_count;

    let cloud_desc = if is_authed {
        "Kütüphane ve izlenme ilerlemeniz izledikçe Stremio hesabınıza yazılır — resmî Stremio veya başka cihazda kaldığınız yerden devam edebilirsiniz"
    } else {
        "Stremio hesabınıza giriş yaptığınızda kütüphane ve izlenme ilerlemeniz izledikçe buluta yazılır — resmî Stremio veya başka cihazda kaldığınız yerden devam edebilirsiniz"
    };

    let cloud_status_line: Option<(String, bool)> = match (
        app.last_cloud_push_status.as_deref(),
        pending_count,
    ) {
        (Some(st), 0) => Some((st.to_string(), false)),
        (Some(st), n) => Some((format!("{st} · {n} bekleyen değişiklik"), true)),
        (None, 0) => None,
        (None, n) => Some((format!("{n} bekleyen değişiklik yeniden denenecek"), true)),
    };

    let portable_desc = format!(
        "Uygulamayı kapatsanız veya silseniz bile kütüphane, izlenme ve koleksiyonlarınız otomatik yedeklenir · {snap_count} günlük anlık görüntü"
    );

    div()
        .id("settings-data-durability-card")
        .p(t.s(20.0))
        .rounded(t.panel_radius())
        .bg(t.bg_elevated)
        .border_1()
        .border_color(t.border_hairline)
        .flex()
        .flex_col()
        .gap(t.s(16.0))
        // Card header
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .text_size(t.s(14.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_primary)
                        .child("Veri Güvencesi & Kalıcı Yedek"),
                )
                .child(
                    div()
                        .text_size(t.s(11.5))
                        .text_color(t.text_muted)
                        .child("Kütüphane, izlenme ilerlemesi, koleksiyon ve puanlarınız 3 katmanlı otomatik korumayla saklanır (API ve hesap anahtarları asla dışa aktarılmaz)"),
                ),
        )
        // Layer 1: Stremio Bulut (İki Yönlü Eşitleme)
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
                .gap(t.s(14.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(t.s(260.0))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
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
                                        .bg(if is_authed { t.status_ok } else { t.text_muted }),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(13.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_primary)
                                        .child("Stremio Bulut (İki Yönlü Eşitleme)"),
                                ),
                        )
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .text_color(t.text_muted)
                                .child(cloud_desc),
                        )
                        .when_some(cloud_status_line, |col, (status_text, is_warn)| {
                            col.child(
                                div()
                                    .text_size(t.s(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if is_warn {
                                        t.status_warn
                                    } else {
                                        t.text_secondary
                                    })
                                    .child(status_text),
                            )
                        }),
                )
                .child(
                    div()
                        .id("settings-cloud-push-all")
                        .flex_shrink_0()
                        .h(t.s(34.0))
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
                        .text_color(if !is_authed || push_busy {
                            t.text_muted
                        } else {
                            t.text_primary
                        })
                        .when(is_authed && !push_busy, |btn| {
                            btn.cursor_pointer().hover(move |s| s.bg(hover_bg))
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.session.is_authenticated() && !this.cloud_push_busy {
                                this.push_all_to_stremio_cloud(cx);
                            }
                        }))
                        .child(if push_busy {
                            "Gönderiliyor..."
                        } else {
                            "Buluta Şimdi Gönder"
                        }),
                ),
        )
        // Layer 2: Otomatik Kalıcı Yedek (Belgeler\AetherPlayer)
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
                .gap(t.s(14.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(t.s(260.0))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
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
                                        .bg(t.status_ok),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(13.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_primary)
                                        .child("Otomatik Kalıcı Yedek (Belgeler\\AetherPlayer)"),
                                ),
                        )
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .text_color(t.text_muted)
                                .child(portable_desc),
                        ),
                )
                .child(
                    div()
                        .id("settings-open-backup-folder")
                        .flex_shrink_0()
                        .h(t.s(34.0))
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
                            this.open_backup_folder(cx);
                        }))
                        .child("Klasörü Aç"),
                ),
        )
        // Layer 3: Taşınabilir Yedek (JSON + Excel/CSV)
        .child(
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
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(t.s(14.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(t.s(260.0))
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .text_size(t.s(13.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_primary)
                                        .child("Taşınabilir Yedek (JSON + Excel/CSV)"),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(11.5))
                                        .text_color(t.text_muted)
                                        .child("Excel, Google Sheets, Trakt ve Letterboxd uyumlu açık CSV + tam JSON yedeği; geri yükleme mevcut kayıtlarınızı silmeden birleştirir"),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .gap(t.s(8.0))
                                .child(
                                    div()
                                        .id("settings-backup-export")
                                        .h(t.s(34.0))
                                        .px(t.s(15.0))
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
                                            this.export_backup(cx);
                                        }))
                                        .child("Şimdi Yedekle (JSON + CSV)"),
                                )
                                .child(
                                    div()
                                        .id("settings-backup-import")
                                        .h(t.s(34.0))
                                        .px(t.s(15.0))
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
                                            this.import_latest_backup(cx);
                                        }))
                                        .child("Yedekten Akıllı Geri Yükle"),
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
    const FREE_PROVIDERS: &[(AiSubtitleProvider, &str)] = &[
        (AiSubtitleProvider::Auto, "Otomatik (Ücretsiz)"),
        (AiSubtitleProvider::FreeCloud, "Ücretsiz Bulut (Reverso)"),
        (AiSubtitleProvider::GoogleTranslate, "Google Translate"),
        (AiSubtitleProvider::BuiltinLocal, "Ücretsiz Yerel AI (GPU)"),
    ];

    let hover_bg = t.bg_surface_hover;
    let cta_hover = t.cta_bg_hover;
    let ai = &app.config.ai_sub;
    let provider = ai.provider;

    let status_ready = match provider {
        AiSubtitleProvider::Auto
        | AiSubtitleProvider::FreeCloud
        | AiSubtitleProvider::GoogleTranslate
        | AiSubtitleProvider::Ollama => true,
        AiSubtitleProvider::BuiltinLocal => app.local_ai_status.ready(),
        AiSubtitleProvider::Gemini
        | AiSubtitleProvider::Groq
        | AiSubtitleProvider::OpenRouter
        | AiSubtitleProvider::OpenAiCompatible => ai.has_explicit_or_env_key(),
    };
    let status_dot_color = if status_ready {
        t.status_ok
    } else {
        t.status_warn
    };
    let engine_summary = app.ai_active_engine_summary_tr();

    let mode_explainer = match provider {
        AiSubtitleProvider::Auto => {
            "Ek kurulum veya API anahtarı gerektirmez — Yerel AI kuruluysa ekran kartında, değilse indirmesiz Ücretsiz Bulut ile anında çevirir."
        }
        AiSubtitleProvider::FreeCloud => {
            "0 MB indirme, API anahtarsız anında nöral Türkçe altyazı çevirisi (Reverso Nöral)."
        }
        AiSubtitleProvider::GoogleTranslate => {
            "0 MB indirme, API anahtarsız ultra hızlı klasik toplu altyazı çevirisi."
        }
        AiSubtitleProvider::BuiltinLocal => {
            "Tamamen çevrimdışı ve sınırsız; Vulkan GPU veya CPU üzerinde çalışır."
        }
        _ => {
            "Özel sağlayıcı etkin; aşağıdan model, sunucu adresi veya API anahtarınızı yönetebilirsiniz."
        }
    };

    let show_local_ai_row = matches!(
        provider,
        AiSubtitleProvider::BuiltinLocal | AiSubtitleProvider::Auto
    );
    let selected_preset = app.config.ai_sub_local_preset;
    let selected_preset_ready = app
        .local_ai_status
        .installed_presets
        .contains(&selected_preset)
        && app.local_ai_status.runtime_installed;
    let installing = app.local_ai_installing;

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
        // Card header + semantic status dot & active engine summary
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
                                .child("Ücretsiz AI Çeviri"),
                        )
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .text_color(t.text_muted)
                                .child("AI Altyazı Çevirisi — API anahtarı veya ücretli abonelik gerekmeden doğal sinema Türkçesi"),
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
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(7.0))
                        .child(
                            div()
                                .flex_shrink_0()
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded_full()
                                .bg(status_dot_color),
                        )
                        .child(
                            div()
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_secondary)
                                .child(engine_summary),
                        ),
                ),
        )
        // 3-Option Free Mode Selector + calm 1-line mode explainer
        .child(
            div()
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
                        .gap(t.s(12.0))
                        .child(
                            div()
                                .text_size(t.s(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_primary)
                                .child("Ücretsiz Mod"),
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
                                .children(FREE_PROVIDERS.iter().map(|&(prov, label)| {
                                    let active = provider == prov;
                                    div()
                                        .id(SharedString::from(format!(
                                            "settings-ai-free-mode-{prov:?}"
                                        )))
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
                                            this.update_config(
                                                |c| {
                                                    let prev_default =
                                                        c.ai_sub.provider.default_model();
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
                                            this.refresh_local_ai_status(cx);
                                        }))
                                        .child(label)
                                })),
                        ),
                )
                .child(
                    div()
                        .text_size(t.s(11.5))
                        .text_color(t.text_muted)
                        .child(mode_explainer),
                ),
        )
        // Clean Built-In Local AI Row (when BuiltinLocal or Auto is selected)
        .when(show_local_ai_row, |card| {
            card.child(
                div()
                    .id("settings-local-ai-row")
                    .pt(t.s(12.0))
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
                            .justify_between()
                            .gap(t.s(12.0))
                            // Left: Preset selector chips with quiet green dot on installed models
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(t.s(6.0))
                                    .child(
                                        div()
                                            .text_size(t.s(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.text_primary)
                                            .child("Dahili Yerel AI Modeli (GPU / CPU)"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .flex_wrap()
                                            .items_center()
                                            .gap(t.s(6.0))
                                            .children(LocalAiModelPreset::ALL.iter().map(
                                                |&preset| {
                                                    let active = selected_preset == preset;
                                                    let installed = app
                                                        .local_ai_status
                                                        .installed_presets
                                                        .contains(&preset);
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "settings-local-ai-preset-{}",
                                                            preset.id()
                                                        )))
                                                        .h(t.s(30.0))
                                                        .px(t.s(11.0))
                                                        .rounded(t.pill_radius())
                                                        .bg(if active {
                                                            t.cta_bg
                                                        } else {
                                                            t.bg_surface
                                                        })
                                                        .border_1()
                                                        .border_color(if active {
                                                            t.cta_bg
                                                        } else {
                                                            t.border_subtle
                                                        })
                                                        .flex()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(t.s(6.0))
                                                        .text_size(t.s(11.0))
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
                                                                if !this.local_ai_installing {
                                                                    this.set_local_ai_preset(
                                                                        preset, cx,
                                                                    );
                                                                }
                                                            },
                                                        ))
                                                        .when(installed, |chip| {
                                                            chip.child(
                                                                div()
                                                                    .flex_shrink_0()
                                                                    .w(px(6.0))
                                                                    .h(px(6.0))
                                                                    .rounded_full()
                                                                    .bg(t.status_ok),
                                                            )
                                                        })
                                                        .child(preset.short_label_tr())
                                                },
                                            )),
                                    ),
                            )
                            // Right: Install progress OR ready badge OR 1-click install CTA
                            .child(if installing {
                                let (stage_lbl, pct, speed_mbps) =
                                    if let Some(ref p) = app.local_ai_install_progress {
                                        (p.stage.clone(), p.pct, p.speed_mbps)
                                    } else {
                                        ("Kurulum hazırlanıyor...".to_string(), 0.0, 0.0)
                                    };
                                let fill_ratio = (pct / 100.0).clamp(0.03, 1.0);
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(t.s(10.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(4.0))
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap(t.s(8.0))
                                                    .child(
                                                        div()
                                                            .text_size(t.s(10.5))
                                                            .text_color(t.text_muted)
                                                            .child(stage_lbl),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(t.s(11.0))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(t.text_primary)
                                                            .child(format!(
                                                                "{pct:.0}% · {speed_mbps:.1} MB/s"
                                                            )),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .w(t.s(200.0))
                                                    .h(px(4.0))
                                                    .rounded_full()
                                                    .bg(t.bg_base)
                                                    .overflow_hidden()
                                                    .child(
                                                        div()
                                                            .h_full()
                                                            .w(gpui::relative(fill_ratio))
                                                            .rounded_full()
                                                            .bg(t.accent),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("settings-local-ai-cancel-btn")
                                            .h(t.s(30.0))
                                            .px(t.s(12.0))
                                            .rounded(t.pill_radius())
                                            .bg(t.bg_surface)
                                            .border_1()
                                            .border_color(t.border_subtle)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(t.s(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.text_primary)
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(hover_bg))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cancel_local_ai_install(cx);
                                            }))
                                            .child("İptal"),
                                    )
                                    .into_any_element()
                            } else if selected_preset_ready {
                                div()
                                    .px(t.s(11.0))
                                    .py(t.s(6.0))
                                    .rounded(t.pill_radius())
                                    .bg(t.bg_surface)
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(t.s(7.0))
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
                                            .text_size(t.s(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.status_ok)
                                            .child("Kurulu ve hazır (GPU/CPU)"),
                                    )
                                    .into_any_element()
                            } else {
                                div()
                                    .id("settings-local-ai-install-btn")
                                    .h(t.s(32.0))
                                    .px(t.s(14.0))
                                    .rounded(t.pill_radius())
                                    .bg(t.bg_surface)
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(t.s(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_primary)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.start_local_ai_install(cx);
                                    }))
                                    .child("Yerel AI'ı Kur (Tek Tık)")
                                    .into_any_element()
                            }),
                    )
                    .when_some(
                        app.local_ai_install_error
                            .as_ref()
                            .filter(|_| !installing),
                        |row, err_msg| {
                            row.child(
                                div()
                                    .text_size(t.s(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.status_err)
                                    .child(err_msg.clone()),
                            )
                        },
                    ),
            )
        })
        // Çeviri Tonu segmented pills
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
                                .id(SharedString::from(format!(
                                    "settings-ai-tone-{}",
                                    tone.id_str()
                                )))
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
        // Test connection primary white CTA + inline status
        .child(
            div()
                .pt(t.s(10.0))
                .border_t_1()
                .border_color(t.border_hairline)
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
        .into_any_element()
}

fn render_ai_advanced_optional_card(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    const CUSTOM_PROVIDERS: &[(AiSubtitleProvider, &str)] = &[
        (AiSubtitleProvider::Ollama, "Ollama"),
        (AiSubtitleProvider::Gemini, "Gemini"),
        (AiSubtitleProvider::Groq, "Groq"),
        (AiSubtitleProvider::OpenRouter, "OpenRouter"),
        (AiSubtitleProvider::OpenAiCompatible, "OpenAI Uyumlu"),
    ];

    let hover_bg = t.bg_surface_hover;
    let ai = &app.config.ai_sub;
    let provider = ai.provider;
    let expanded = app.ai_advanced_expanded;

    let show_api_key = provider != AiSubtitleProvider::Ollama;
    let show_ollama_chips = !app.ai_ollama_models.is_empty();
    let env_var_hint = ai.detected_env_var_label();
    let model_placeholder = if matches!(
        provider,
        AiSubtitleProvider::Auto
            | AiSubtitleProvider::FreeCloud
            | AiSubtitleProvider::GoogleTranslate
            | AiSubtitleProvider::BuiltinLocal
    ) {
        "İsteğe bağlı özel model adı (ör: gemini-2.5-flash)".to_string()
    } else {
        format!("Varsayılan: {}", provider.default_model())
    };
    let api_key_placeholder = if env_var_hint.is_some() {
        "Ortam değişkeninden algılandı (özel anahtar için yazın)"
    } else {
        "İsteğe bağlı API anahtarı (Ctrl+V)..."
    };
    let url_placeholder = if matches!(
        provider,
        AiSubtitleProvider::Ollama | AiSubtitleProvider::OpenAiCompatible
    ) {
        provider.default_base_url().to_string()
    } else {
        AiSubtitleProvider::Ollama.default_base_url().to_string()
    };

    div()
        .id("settings-ai-advanced-card")
        .rounded(t.panel_radius())
        .bg(t.bg_elevated)
        .border_1()
        .border_color(t.border_hairline)
        .flex()
        .flex_col()
        // Clickable hairline header row (collapsed by default when no API key is configured)
        .child(
            div()
                .id("settings-ai-advanced-toggle")
                .px(t.s(18.0))
                .py(t.s(14.0))
                .rounded(t.panel_radius())
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(t.s(12.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_ai_advanced_panel(cx);
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(t.s(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_primary)
                                .child("Özel Model & API Anahtarı (İsteğe Bağlı)"),
                        )
                        .child(
                            div()
                                .text_size(t.s(11.0))
                                .text_color(t.text_muted)
                                .child("İsterseniz harici Ollama, Gemini, Groq, OpenRouter veya OpenAI uyumlu kendi anahtarınızı bağlayın"),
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
                                .px(t.s(8.0))
                                .py(px(3.0))
                                .rounded(t.pill_radius())
                                .bg(t.bg_surface)
                                .text_size(t.s(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_muted)
                                .child("İsteğe Bağlı"),
                        )
                        .child(
                            div()
                                .px(t.s(10.0))
                                .py(px(4.0))
                                .rounded(t.pill_radius())
                                .bg(t.bg_base)
                                .border_1()
                                .border_color(t.border_hairline)
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_secondary)
                                .child(if expanded { "Gizle" } else { "Aç" }),
                        ),
                ),
        )
        // Expanded custom provider configuration
        .when(expanded, |card| {
            card.child(
                div()
                    .px(t.s(18.0))
                    .pt(t.s(14.0))
                    .pb(t.s(18.0))
                    .border_t_1()
                    .border_color(t.border_hairline)
                    .flex()
                    .flex_col()
                    .gap(t.s(14.0))
                    // Custom provider chips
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
                                    .text_size(t.s(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_primary)
                                    .child("Özel Sağlayıcı"),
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
                                    .children(CUSTOM_PROVIDERS.iter().map(|&(prov, label)| {
                                        let active = provider == prov;
                                        div()
                                            .id(SharedString::from(format!(
                                                "settings-ai-prov-{prov:?}"
                                            )))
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
                                            .hover(move |s| {
                                                if active { s } else { s.bg(hover_bg) }
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.update_config(
                                                    |c| {
                                                        let prev_default =
                                                            c.ai_sub.provider.default_model();
                                                        c.ai_sub.provider = prov;
                                                        if !prev_default.is_empty()
                                                            && c.ai_sub.model.trim()
                                                                == prev_default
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
                                            .child(label)
                                    })),
                            ),
                    )
                    // Model + Masked API Key inputs
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .gap(t.s(12.0))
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
                                        render_pro_text_input(
                                            ProTextInputSpec::new(
                                                "settings-ai-model-input",
                                                ActiveInput::AiModel,
                                                &ai.model,
                                                &model_placeholder,
                                                app,
                                                t,
                                            )
                                            .height(t.s(36.0))
                                            .radius(t.button_radius())
                                            .font_size(t.s(12.0))
                                            .px_pad(t.s(12.0))
                                            .bg(t.bg_base)
                                            .bg_focused(t.bg_base)
                                            .border(t.border_subtle)
                                            .show_clear_button(true),
                                            t,
                                            cx,
                                        )
                                        .w_full(),
                                    )
                                    .when(provider == AiSubtitleProvider::Gemini, |col| {
                                        const GEMINI_SPEED_PRESETS: &[(&str, &str, &str)] = &[
                                            (
                                                "settings-gemini-preset-flash",
                                                "gemini-2.5-flash",
                                                "Dengeli & Hızlı",
                                            ),
                                            (
                                                "settings-gemini-preset-flash-lite",
                                                "gemini-2.5-flash-lite",
                                                "Ultra Hızlı",
                                            ),
                                        ];
                                        let cur_model = ai.model.trim();
                                        col.child(
                                            div()
                                                .pt(px(2.0))
                                                .flex()
                                                .flex_row()
                                                .flex_wrap()
                                                .items_center()
                                                .gap(t.s(6.0))
                                                .children(GEMINI_SPEED_PRESETS.iter().map(
                                                    |&(chip_id, model_id, badge_tr)| {
                                                        let selected = if model_id
                                                            == "gemini-2.5-flash"
                                                        {
                                                            cur_model.is_empty()
                                                                || cur_model
                                                                    .eq_ignore_ascii_case(model_id)
                                                        } else {
                                                            cur_model.eq_ignore_ascii_case(model_id)
                                                        };
                                                        let chosen_model = model_id.to_string();
                                                        div()
                                                            .id(chip_id)
                                                            .px(t.s(10.0))
                                                            .py(px(4.0))
                                                            .rounded(t.pill_radius())
                                                            .bg(if selected {
                                                                t.cta_bg
                                                            } else {
                                                                t.bg_surface
                                                            })
                                                            .border_1()
                                                            .border_color(if selected {
                                                                t.cta_bg
                                                            } else {
                                                                t.border_subtle
                                                            })
                                                            .flex()
                                                            .flex_row()
                                                            .items_center()
                                                            .gap(t.s(6.0))
                                                            .cursor_pointer()
                                                            .hover(move |s| {
                                                                if selected {
                                                                    s
                                                                } else {
                                                                    s.bg(hover_bg)
                                                                }
                                                            })
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    let next_model =
                                                                        chosen_model.clone();
                                                                    this.update_config(
                                                                        |c| {
                                                                            c.ai_sub.model =
                                                                                next_model;
                                                                        },
                                                                        cx,
                                                                    );
                                                                    this.ai_sub_needs_setup = false;
                                                                    this.ai_test_status = None;
                                                                    cx.notify();
                                                                },
                                                            ))
                                                            .child(
                                                                div()
                                                                    .text_size(t.s(11.0))
                                                                    .font_weight(if selected {
                                                                        FontWeight::SEMIBOLD
                                                                    } else {
                                                                        FontWeight::MEDIUM
                                                                    })
                                                                    .text_color(if selected {
                                                                        t.cta_text
                                                                    } else {
                                                                        t.text_primary
                                                                    })
                                                                    .child(model_id),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_size(t.s(10.5))
                                                                    .text_color(if selected {
                                                                        t.cta_text
                                                                    } else {
                                                                        t.text_muted
                                                                    })
                                                                    .child(badge_tr),
                                                            )
                                                    },
                                                )),
                                        )
                                    }),
                            )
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
                                            render_pro_text_input(
                                                ProTextInputSpec::new(
                                                    "settings-ai-apikey-input",
                                                    ActiveInput::AiApiKey,
                                                    &ai.api_key,
                                                    api_key_placeholder,
                                                    app,
                                                    t,
                                                )
                                                .height(t.s(36.0))
                                                .radius(t.button_radius())
                                                .font_size(t.s(12.0))
                                                .px_pad(t.s(12.0))
                                                .bg(t.bg_base)
                                                .bg_focused(t.bg_base)
                                                .border(t.border_subtle)
                                                .masked(true)
                                                .show_clear_button(true),
                                                t,
                                                cx,
                                            )
                                            .w_full(),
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
                                            .id(SharedString::from(format!(
                                                "settings-ollama-model-{idx}"
                                            )))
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
                                            .hover(move |s| {
                                                if selected { s } else { s.bg(hover_bg) }
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let chosen = pick.clone();
                                                this.update_config(
                                                    |c| c.ai_sub.model = chosen,
                                                    cx,
                                                );
                                                this.ai_sub_needs_setup = false;
                                                this.ai_test_status = None;
                                                cx.notify();
                                            }))
                                            .child(model_name.clone())
                                    },
                                )),
                        )
                    })
                    // Sunucu URL + Ollama Modellerini Tara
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
                                        render_pro_text_input(
                                            ProTextInputSpec::new(
                                                "settings-ai-baseurl-input",
                                                ActiveInput::AiBaseUrl,
                                                &ai.base_url,
                                                &url_placeholder,
                                                app,
                                                t,
                                            )
                                            .height(t.s(36.0))
                                            .radius(t.button_radius())
                                            .font_size(t.s(12.0))
                                            .px_pad(t.s(12.0))
                                            .bg(t.bg_base)
                                            .bg_focused(t.bg_base)
                                            .border(t.border_subtle)
                                            .show_clear_button(true),
                                            t,
                                            cx,
                                        )
                                        .flex_1()
                                        .min_w(t.s(260.0)),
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
                    ),
            )
        })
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
