use gpui::{
    div, img, prelude::*, px, rgba, AnyElement, Context, FontWeight, MouseButton, ObjectFit,
    ScrollEvent, SharedString,
};

use crate::api::stremio::{
    extract_url_host, AddonCatalogCategory, AddonCatalogEntry, AddonCatalogTab, AddonHealthStatus,
    InstalledAddon,
};
use crate::app::{ActiveInput, AetherApp, FirstRunBootstrapState, SettingsTab};
use crate::core::config::{
    AiSubtitleProvider, AiSubtitleTone, HoverDelayMode, LocalAiModelPreset, PreferredLang,
    StreamProfile, SubtitleStylePreset, ThemeId, UiScale,
};
use crate::core::runtime_bootstrap::{RuntimeComponent, RuntimeHealthSnapshot};
use crate::core::updater::{
    UpdateCheckOutcome, UpdateProgress, APP_VERSION, GITHUB_RELEASES_URL,
};
use crate::core::win_integration::{ProtocolHandlerStatus, ShortcutStatus};
use crate::ui::image_cache::DEFAULT_MAX_IMAGES;
use crate::ui::theme::ThemeTokens;
use crate::ui::{
    format_relative_time_tr, icon_check, icon_plus, icon_search_glass, render_pro_text_input,
    render_text_tab, truncate_words, ProTextInputSpec,
};

// ============================================================================
// EKLENTİLER (1:1 STREMIO ADDONS HUB + HEALTH SCANNER + STREMIO LOGIN)
// ============================================================================

const MAX_CATALOG_ROWS_DISPLAYED: usize = 120;

fn addons_tab_slug(tab: AddonCatalogTab) -> &'static str {
    match tab {
        AddonCatalogTab::Installed => "installed",
        AddonCatalogTab::Community => "community",
        AddonCatalogTab::Official => "official",
    }
}

fn addons_category_slug(cat: AddonCatalogCategory) -> &'static str {
    match cat {
        AddonCatalogCategory::All => "all",
        AddonCatalogCategory::Featured => "featured",
        AddonCatalogCategory::Streams => "streams",
        AddonCatalogCategory::Catalogs => "catalogs",
        AddonCatalogCategory::Subtitles => "subtitles",
        AddonCatalogCategory::Movies => "movies",
        AddonCatalogCategory::Series => "series",
        AddonCatalogCategory::Anime => "anime",
    }
}

fn addon_monogram(name: &str) -> String {
    let words: Vec<&str> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let initials: String = if words.len() >= 2 {
        let mut s = String::new();
        if let Some(c1) = words[0].chars().next() {
            s.push(c1);
        }
        if let Some(c2) = words[1].chars().next() {
            s.push(c2);
        }
        s
    } else if let Some(first) = words.first() {
        first.chars().take(2).collect()
    } else {
        "AD".to_string()
    };
    let upper: String = initials.chars().flat_map(|c| c.to_uppercase()).collect();
    if upper.is_empty() {
        "AD".to_string()
    } else {
        upper.chars().take(2).collect()
    }
}

fn is_raster_logo_url(url: &str) -> bool {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return false;
    }
    let path_only = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    !path_only.to_ascii_lowercase().ends_with(".svg")
}

fn render_addon_monogram_box(monogram: String, t: &ThemeTokens) -> AnyElement {
    div()
        .size_full()
        .bg(t.bg_surface)
        .flex()
        .items_center()
        .justify_center()
        .text_size(t.s(12.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.text_secondary)
        .child(monogram)
        .into_any_element()
}

fn render_addon_logo(name: &str, logo_url: Option<&str>, t: &ThemeTokens) -> AnyElement {
    let sz = t.s(36.0);
    let monogram = addon_monogram(name);
    let raster_url = logo_url
        .map(str::trim)
        .filter(|u| is_raster_logo_url(u))
        .map(str::to_string);

    let container = div()
        .flex_shrink_0()
        .w(sz)
        .h(sz)
        .rounded(px(8.0))
        .overflow_hidden()
        .bg(t.bg_surface)
        .border_1()
        .border_color(t.border_hairline);

    if let Some(url) = raster_url {
        let load_mono = monogram.clone();
        let fallback_mono = monogram;
        let tok = *t;
        container
            .child(
                img(url)
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .with_loading(move || render_addon_monogram_box(load_mono.clone(), &tok))
                    .with_fallback(move || render_addon_monogram_box(fallback_mono.clone(), &tok)),
            )
            .into_any_element()
    } else {
        container
            .child(render_addon_monogram_box(monogram, t))
            .into_any_element()
    }
}

fn addon_entry_micro_tags(resources: &[String], types: &[String]) -> Vec<&'static str> {
    let mut tags: Vec<&'static str> = Vec::new();
    let mut push_unique = |label: &'static str| {
        if !tags.contains(&label) {
            tags.push(label);
        }
    };
    for r in resources {
        if r.eq_ignore_ascii_case("stream") {
            push_unique("Akış");
        } else if r.eq_ignore_ascii_case("subtitles") {
            push_unique("Altyazı");
        } else if r.eq_ignore_ascii_case("catalog") {
            push_unique("Katalog");
        }
    }
    for ty in types {
        if ty.eq_ignore_ascii_case("movie") {
            push_unique("Film");
        } else if ty.eq_ignore_ascii_case("series") {
            push_unique("Dizi");
        } else if ty.eq_ignore_ascii_case("anime") {
            push_unique("Anime");
        }
    }
    tags
}

fn find_installed_addon_url(entry: &AddonCatalogEntry, installed: &[InstalledAddon]) -> String {
    let norm_entry = entry
        .transport_url
        .trim()
        .trim_end_matches('/')
        .to_ascii_lowercase();
    let id_low = entry.id.trim().to_ascii_lowercase();
    installed
        .iter()
        .find(|a| {
            a.transport_url
                .trim()
                .trim_end_matches('/')
                .to_ascii_lowercase()
                == norm_entry
                || (!id_low.is_empty() && a.id.trim().eq_ignore_ascii_case(&id_low))
        })
        .map(|a| a.transport_url.clone())
        .unwrap_or_else(|| entry.transport_url.clone())
}

pub fn render_addons(app: &AetherApp, t: &ThemeTokens, cx: &mut Context<AetherApp>) -> AnyElement {
    let hover_control = t.bg_control_hover;
    let hover_border = t.border_strong;

    let total_addons = app.session.addons.len();
    let enabled_addons = app.session.addons.iter().filter(|a| a.enabled).count();
    let community_count = app.addons_catalog_bundle.community.len();
    let official_count = app.addons_catalog_bundle.official.len();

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

    let show_starter_pack = app.addons_tab == AddonCatalogTab::Community
        || (app.addons_tab == AddonCatalogTab::Installed && total_addons < 5);

    div()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        // 1. Fixed Minimal Header Bar + 3-Tab Switcher (Yüklü / Topluluk / Resmi)
        .child(
            div()
                .flex_shrink_0()
                .w_full()
                .px(t.s(28.0))
                .pt(t.s(20.0))
                .border_b_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_col()
                .gap(t.s(12.0))
                .child(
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
                        // Right utility cluster: Dizini Yenile + Streaming Server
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
                                        .id("addons-refresh-catalog")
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
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(if app.addons_catalog_loading {
                                            t.text_muted
                                        } else {
                                            t.text_secondary
                                        })
                                        .cursor_pointer()
                                        .hover(move |s| {
                                            s.bg(hover_control).border_color(hover_border)
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.refresh_addon_catalog(true, cx);
                                        }))
                                        .child(if app.addons_catalog_loading {
                                            "Yenileniyor..."
                                        } else {
                                            "Dizini Yenile"
                                        }),
                                )
                                .child(
                                    div()
                                        .id("addons-refresh-server")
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
                                        .hover(move |s| {
                                            s.bg(hover_control).border_color(hover_border)
                                        })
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
                        ),
                )
                // 3-Tab Borderless Switcher: Yüklü | Topluluk | Resmi
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(t.s(22.0))
                        .children(AddonCatalogTab::ALL.iter().map(|&tab| {
                            let active = app.addons_tab == tab;
                            let count = match tab {
                                AddonCatalogTab::Installed => total_addons,
                                AddonCatalogTab::Community => community_count,
                                AddonCatalogTab::Official => official_count,
                            };
                            render_text_tab(
                                format!("addons-tab-{}", addons_tab_slug(tab)),
                                tab.label(),
                                Some(count),
                                active,
                                t,
                                move |this, _, _, cx| {
                                    this.set_addons_tab(tab, cx);
                                },
                                cx,
                            )
                        })),
                ),
        )
        // 2. Slim Stremio Account Hairline Bar (100% optional — works standalone without Stremio!)
        .child(render_addons_stremio_account_bar(app, t, cx))
        // 3. Smooth-scrolling body: Custom Manifest URL + Starter Pack Card + Active Tab Content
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
                        // Slim Single-Row "Özel Eklenti Ekle" Bar
                        .child(render_addons_custom_url_bar(app, t, cx))
                        // 1-Click "Hızlı Başlangıç Paketi" Card
                        .when(show_starter_pack, |col| {
                            col.child(render_starter_pack_card(app, t, cx))
                        })
                        // Active Tab Section
                        .child(match app.addons_tab {
                            AddonCatalogTab::Installed => {
                                render_addons_installed_section(app, t, cx)
                            }
                            AddonCatalogTab::Community | AddonCatalogTab::Official => {
                                render_addons_catalog_section(app, t, cx)
                            }
                        }),
                ),
        )
        .into_any_element()
}

/// 1-Click Starter Pack Card equipping brand-new / non-Stremio users with 8 verified free addons.
fn render_starter_pack_card(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let cta_hover = t.cta_bg_hover;
    let hover_control = t.bg_control_hover;
    let starter_entries: Vec<&AddonCatalogEntry> = app
        .addons_catalog_bundle
        .featured
        .iter()
        .filter(|e| e.starter_pack)
        .collect();
    let starter_total = starter_entries.len().max(8);
    let starter_installed = starter_entries
        .iter()
        .filter(|e| e.is_installed_in(&app.session.addons))
        .count();
    let all_installed = !starter_entries.is_empty() && starter_installed >= starter_entries.len();
    let installing = app.starter_pack_installing;

    div()
        .id("addons-starter-pack-card")
        .w_full()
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
        .gap(t.s(14.0))
        .child(
            div()
                .flex_1()
                .min_w(t.s(280.0))
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(t.s(8.0))
                        .child(
                            div()
                                .flex_shrink_0()
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded_full()
                                .bg(if all_installed { t.status_ok } else { t.accent }),
                        )
                        .child(
                            div()
                                .text_size(t.s(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_primary)
                                .child("Hızlı Başlangıç Paketi"),
                        )
                        .child(
                            div()
                                .px(px(7.0))
                                .py(px(2.0))
                                .rounded(px(5.0))
                                .bg(if all_installed {
                                    t.status_ok_bg
                                } else {
                                    rgba(0xffffff0e)
                                })
                                .text_size(t.s(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if all_installed {
                                    t.status_ok
                                } else {
                                    t.text_secondary
                                })
                                .child(format!("{starter_installed}/{starter_total} kurulu")),
                        )
                        .child(
                            div()
                                .text_size(t.s(11.0))
                                .text_color(t.text_muted)
                                .child("Ücretsiz · Hesap Gerektirmez"),
                        ),
                )
                .child(
                    div()
                        .text_size(t.s(12.0))
                        .line_height(t.s(17.0))
                        .text_color(t.text_secondary)
                        .child("Tek tıkla 8 doğrulanmış ücretsiz eklentiyi kurun: Torrentio, Comet, MediaFusion, TMDB, Streaming Catalogs, Anime Kitsu, OpenSubtitles v3 ve Cinemeta."),
                ),
        )
        .child(
            div()
                .id("addons-install-starter-pack")
                .flex_shrink_0()
                .h(t.s(34.0))
                .px(t.s(16.0))
                .rounded(t.pill_radius())
                .bg(if installing {
                    t.bg_control
                } else if all_installed {
                    t.bg_surface
                } else {
                    t.cta_bg
                })
                .border_1()
                .border_color(if installing {
                    t.border_hairline
                } else if all_installed {
                    t.border_subtle
                } else {
                    t.cta_bg
                })
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .text_size(t.s(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if installing {
                    t.text_muted
                } else if all_installed {
                    t.text_primary
                } else {
                    t.cta_text
                })
                .when(!installing, |btn| {
                    btn.cursor_pointer().hover(move |s| {
                        if all_installed {
                            s.bg(hover_control)
                        } else {
                            s.bg(cta_hover)
                        }
                    })
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    if !this.starter_pack_installing {
                        this.install_starter_addon_pack(cx);
                    }
                }))
                .when(all_installed && !installing, |btn| {
                    btn.child(icon_check(t.s(11.0), t.status_ok))
                })
                .child(if installing {
                    "Başlangıç Paketi Kuruluyor..."
                } else if all_installed {
                    "Tüm Paket Kurulu (Yenile)"
                } else {
                    "Hızlı Başlangıç Paketini Kur"
                }),
        )
        .into_any_element()
}

/// Tab 1 (`Yüklü`): Health scanner toolbar + upgraded flat hairline rows with 36x36 logos and Yapılandır action.
fn render_addons_installed_section(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let hover_control = t.bg_control_hover;
    let hover_border = t.border_strong;
    let hover_row = rgba(0xffffff06);
    let hover_surface = t.bg_surface_hover;
    let text_primary = t.text_primary;
    let status_err = t.status_err;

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

    let visible_addons: Vec<(usize, &InstalledAddon)> = app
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
        .w_full()
        .flex()
        .flex_col()
        .gap(t.s(12.0))
        // Quiet Monochrome Health Summary & Filter Toolbar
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
                                .hover(move |s| s.bg(hover_control).border_color(hover_border))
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
                        .hover(move |s| s.bg(hover_control).border_color(hover_border))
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
        // Clean Hairline-Divided Flat Installed Addon Rows
        .child(if visible_addons.is_empty() {
            div()
                .w_full()
                .py(t.s(44.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(t.s(10.0))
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
                .child(if app.health_only_errors {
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
                        .child("Tüm Eklentileri Göster")
                        .into_any_element()
                } else {
                    div()
                        .id("addons-browse-community-empty")
                        .h(t.s(32.0))
                        .px(t.s(14.0))
                        .rounded(t.pill_radius())
                        .bg(t.bg_control)
                        .border_1()
                        .border_color(t.border_subtle)
                        .flex()
                        .items_center()
                        .text_size(t.s(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text_primary)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_control).border_color(hover_border))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_addons_tab(AddonCatalogTab::Community, cx);
                        }))
                        .child("Topluluk Eklentilerine Göz At")
                        .into_any_element()
                })
                .into_any_element()
        } else {
            div()
                .w_full()
                .flex()
                .flex_col()
                .children(visible_addons.into_iter().map(|(idx, addon)| {
                    let health = app
                        .health_results
                        .iter()
                        .find(|r| r.transport_url.eq_ignore_ascii_case(&addon.transport_url));
                    let url_toggle = addon.transport_url.clone();
                    let url_remove = addon.transport_url.clone();
                    let cfg_url = addon.configure_url();
                    let host = extract_url_host(&addon.transport_url);
                    let enabled = addon.enabled;
                    let is_debrid = addon.is_debrid_addon();
                    let has_debrid = app.config.has_debrid;
                    let can_remove = !addon.is_cinemeta();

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
                                summary_parts.push(format!("{} ms · Yavaş", h.latency_ms));
                            }
                            AddonHealthStatus::Error => {
                                summary_parts.push(format!("Hatalı ({})", h.reason_tr));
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
                        .gap(t.s(14.0))
                        .hover(move |s| s.bg(hover_row))
                        // Left: 36x36 logo + crisp 6px health dot + Name + single-line summary
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(12.0))
                                .child(render_addon_logo(
                                    &addon.name,
                                    addon.logo.as_deref(),
                                    t,
                                ))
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
                        // Right: optional Yapılandır + quiet toggle switch + Kaldır slot
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(10.0))
                                .when_some(cfg_url, |row, url| {
                                    row.child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "addon-installed-cfg-{idx}"
                                            )))
                                            .h(t.s(26.0))
                                            .px(t.s(10.0))
                                            .rounded(px(6.0))
                                            .bg(t.bg_control)
                                            .border_1()
                                            .border_color(t.border_hairline)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(t.s(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.text_secondary)
                                            .cursor_pointer()
                                            .hover(move |s| {
                                                s.bg(hover_control)
                                                    .border_color(hover_border)
                                                    .text_color(text_primary)
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.open_addon_configure_page(url.clone(), cx);
                                            }))
                                            .child("Yapılandır"),
                                    )
                                })
                                .child(
                                    div()
                                        .id(SharedString::from(format!("addon-toggle-{idx}")))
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
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.toggle_addon_enabled(url_toggle.clone(), cx);
                                        }))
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
                                        .when(can_remove, |slot| {
                                            slot.child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "addon-del-{idx}"
                                                    )))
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
                                                        s.bg(hover_surface).text_color(status_err)
                                                    })
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.uninstall_addon_by_url(
                                                            url_remove.clone(),
                                                            cx,
                                                        );
                                                    }))
                                                    .child("Kaldır"),
                                            )
                                        }),
                                ),
                        )
                }))
                .into_any_element()
        })
        .into_any_element()
}

/// Tabs 2 & 3 (`Topluluk` & `Resmi`): Live search + wrapping category strip + 1:1 Stremio catalog rows.
fn render_addons_catalog_section(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let hover_control = t.bg_control_hover;
    let hover_border = t.border_strong;
    let search_focused = app.active_input == ActiveInput::AddonsCatalogSearch;

    let source_entries: &[AddonCatalogEntry] = match app.addons_tab {
        AddonCatalogTab::Official => &app.addons_catalog_bundle.official,
        AddonCatalogTab::Community | AddonCatalogTab::Installed => {
            &app.addons_catalog_bundle.community
        }
    };

    let filtered: Vec<&AddonCatalogEntry> = source_entries
        .iter()
        .filter(|entry| {
            entry.matches_category(app.addons_category)
                && entry.matches_query(&app.addons_catalog_search)
        })
        .collect();
    let total_matched = filtered.len();
    let capped_count = total_matched.min(MAX_CATALOG_ROWS_DISPLAYED);
    let has_more = total_matched > capped_count;

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(t.s(12.0))
        // Live Search Bar + Category Filter Pills Strip
        .child(
            div()
                .w_full()
                .pb(t.s(12.0))
                .border_b_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_col()
                .gap(t.s(10.0))
                // Search row + live result counter
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(t.s(12.0))
                        .child(
                            render_pro_text_input(
                                ProTextInputSpec::new(
                                    "addons-catalog-search-input",
                                    ActiveInput::AddonsCatalogSearch,
                                    &app.addons_catalog_search,
                                    "Eklenti ara (Torrentio, altyazı, anime, katalog...)",
                                    app,
                                    t,
                                )
                                .height(t.s(36.0))
                                .radius(px(9.0))
                                .font_size(t.s(12.5))
                                .px_pad(t.s(12.0))
                                .bg(t.bg_control)
                                .bg_focused(t.bg_elevated)
                                .border(t.border_hairline)
                                .leading_icon(icon_search_glass(
                                    t.s(13.0),
                                    if search_focused {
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
                            .min_w(t.s(240.0))
                            .max_w(t.s(460.0)),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(8.0))
                                .when(app.addons_catalog_loading, |row| {
                                    row.child(
                                        div()
                                            .w(px(6.0))
                                            .h(px(6.0))
                                            .rounded_full()
                                            .bg(t.accent),
                                    )
                                    .child(
                                        div()
                                            .text_size(t.s(11.5))
                                            .text_color(t.text_muted)
                                            .child("Dizin güncelleniyor..."),
                                    )
                                })
                                .child(
                                    div()
                                        .text_size(t.s(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_muted)
                                        .child(format!("{total_matched} eklenti")),
                                ),
                        ),
                )
                // Wrapping Category Pills Strip
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(t.s(6.0))
                        .children(AddonCatalogCategory::ALL.iter().map(|&cat| {
                            let active = app.addons_category == cat;
                            div()
                                .id(SharedString::from(format!(
                                    "addons-cat-{}",
                                    addons_category_slug(cat)
                                )))
                                .h(t.s(28.0))
                                .px(t.s(12.0))
                                .rounded(t.pill_radius())
                                .bg(if active { t.cta_bg } else { t.bg_control })
                                .border_1()
                                .border_color(if active {
                                    t.cta_bg
                                } else {
                                    t.border_hairline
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
                                    if active {
                                        s
                                    } else {
                                        s.bg(hover_control).border_color(hover_border)
                                    }
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.set_addons_category(cat, cx);
                                }))
                                .child(cat.label())
                        })),
                ),
        )
        // Hairline Catalog Rows or Empty State
        .child(if filtered.is_empty() {
            div()
                .w_full()
                .py(t.s(44.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(t.s(10.0))
                .child(
                    div()
                        .text_size(t.s(14.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text_primary)
                        .child("Filtreye uygun eklenti bulunamadı"),
                )
                .child(
                    div()
                        .id("addons-catalog-reset-filters")
                        .h(t.s(30.0))
                        .px(t.s(13.0))
                        .rounded(px(8.0))
                        .bg(t.bg_control)
                        .border_1()
                        .border_color(t.border_subtle)
                        .flex()
                        .items_center()
                        .text_size(t.s(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text_secondary)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_control).border_color(hover_border))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.addons_catalog_search.clear();
                            this.set_addons_category(AddonCatalogCategory::All, cx);
                        }))
                        .child("Filtreleri Sıfırla"),
                )
                .into_any_element()
        } else {
            div()
                .w_full()
                .flex()
                .flex_col()
                .children(
                    filtered
                        .into_iter()
                        .take(capped_count)
                        .enumerate()
                        .map(|(idx, entry)| render_catalog_addon_row(idx, entry, app, t, cx)),
                )
                .when(has_more, |col| {
                    col.child(
                        div()
                            .w_full()
                            .py(t.s(14.0))
                            .flex()
                            .justify_center()
                            .text_size(t.s(11.5))
                            .text_color(t.text_muted)
                            .child(format!(
                                "İlk {capped_count} / {total_matched} eklenti gösteriliyor — daraltmak için kategori veya arama kullanın."
                            )),
                    )
                })
                .into_any_element()
        })
        .into_any_element()
}

fn render_catalog_addon_row(
    idx: usize,
    entry: &AddonCatalogEntry,
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let hover_row = rgba(0xffffff06);
    let hover_control = t.bg_control_hover;
    let hover_border = t.border_strong;
    let hover_surface = t.bg_surface_hover;
    let cta_hover = t.cta_bg_hover;
    let text_primary = t.text_primary;
    let status_err = t.status_err;

    let installed = entry.is_installed_in(&app.session.addons);
    let url_key = entry.transport_url.trim().to_ascii_lowercase();
    let installing = app.addons_installing_urls.contains(&url_key);
    let cfg_url = entry.configure_url();
    let install_url = entry.transport_url.clone();
    let uninstall_url = if installed {
        find_installed_addon_url(entry, &app.session.addons)
    } else {
        entry.transport_url.clone()
    };
    let can_remove = !entry.id.eq_ignore_ascii_case("com.linvo.cinemeta");
    let desc_clean = truncate_words(entry.description.trim(), 180);
    let micro_tags = addon_entry_micro_tags(&entry.resources, &entry.types);
    let is_recommended = entry.featured || entry.starter_pack;
    let is_configurable = entry.configurable || entry.configuration_required;

    div()
        .id(SharedString::from(format!("catalog-addon-row-{idx}")))
        .w_full()
        .px(t.s(8.0))
        .py(t.s(13.0))
        .border_b_1()
        .border_color(t.border_hairline)
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(t.s(14.0))
        .hover(move |s| s.bg(hover_row))
        // Left: 36x36 logo + Name/Version/Pills + 1-2 line Description + Micro-tags
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_row()
                .items_start()
                .gap(t.s(12.0))
                .child(render_addon_logo(&entry.name, entry.logo.as_deref(), t))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        // Title + version + subtle badges
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap(t.s(6.0))
                                .child(
                                    div()
                                        .text_size(t.s(13.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_primary)
                                        .child(entry.name.clone()),
                                )
                                .when(!entry.version.trim().is_empty(), |row| {
                                    row.child(
                                        div()
                                            .text_size(t.s(11.0))
                                            .text_color(t.text_muted)
                                            .child(format!("v{}", entry.version.trim())),
                                    )
                                })
                                .when(entry.official, |row| {
                                    row.child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(1.5))
                                            .rounded(px(4.0))
                                            .bg(t.status_info_bg)
                                            .text_size(t.s(10.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.status_info)
                                            .child("Resmi"),
                                    )
                                })
                                .when(is_recommended, |row| {
                                    row.child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(1.5))
                                            .rounded(px(4.0))
                                            .bg(rgba(0xffffff0f))
                                            .text_size(t.s(10.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.text_secondary)
                                            .child("Önerilen"),
                                    )
                                })
                                .when(is_configurable, |row| {
                                    row.child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(1.5))
                                            .rounded(px(4.0))
                                            .bg(t.bg_control)
                                            .border_1()
                                            .border_color(t.border_hairline)
                                            .text_size(t.s(10.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.text_muted)
                                            .child("Yapılandırılabilir"),
                                    )
                                }),
                        )
                        // 1-2 line truncated description
                        .when(!desc_clean.is_empty(), |col| {
                            col.child(
                                div()
                                    .text_size(t.s(12.0))
                                    .line_height(t.s(16.5))
                                    .text_color(t.text_secondary)
                                    .line_clamp(2)
                                    .child(desc_clean),
                            )
                        })
                        // Resource & type micro-tags
                        .when(!micro_tags.is_empty(), |col| {
                            col.child(
                                div()
                                    .pt(px(1.0))
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(5.0))
                                    .children(micro_tags.into_iter().map(|tag| {
                                        div()
                                            .px(px(6.0))
                                            .py(px(1.5))
                                            .rounded(px(4.0))
                                            .bg(rgba(0xffffff08))
                                            .text_size(t.s(10.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.text_muted)
                                            .child(tag)
                                    })),
                            )
                        }),
                ),
        )
        // Right Action Cluster
        .child(if installed {
            div()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(8.0))
                .child(
                    div()
                        .h(t.s(28.0))
                        .px(t.s(10.0))
                        .rounded(t.pill_radius())
                        .bg(t.status_ok_bg)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(icon_check(t.s(10.5), t.status_ok))
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.status_ok)
                                .child("Kurulu"),
                        ),
                )
                .when_some(cfg_url, |row, url| {
                    row.child(
                        div()
                            .id(SharedString::from(format!("catalog-cfg-inst-{idx}")))
                            .h(t.s(28.0))
                            .px(t.s(10.0))
                            .rounded(px(7.0))
                            .bg(t.bg_control)
                            .border_1()
                            .border_color(t.border_hairline)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(t.s(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_secondary)
                            .cursor_pointer()
                            .hover(move |s| {
                                s.bg(hover_control)
                                    .border_color(hover_border)
                                    .text_color(text_primary)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_addon_configure_page(url.clone(), cx);
                            }))
                            .child("Yapılandır"),
                    )
                })
                .when(can_remove, |row| {
                    row.child(
                        div()
                            .id(SharedString::from(format!("catalog-uninstall-{idx}")))
                            .h(t.s(28.0))
                            .px(t.s(9.0))
                            .rounded(px(7.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(t.s(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_muted)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_surface).text_color(status_err))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.uninstall_addon_by_url(uninstall_url.clone(), cx);
                            }))
                            .child("Kaldır"),
                    )
                })
                .into_any_element()
        } else {
            let show_pre_configure = entry.configuration_required;
            div()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(8.0))
                .when_some(
                    cfg_url.filter(|_| show_pre_configure),
                    |row, url| {
                        row.child(
                            div()
                                .id(SharedString::from(format!("catalog-cfg-pre-{idx}")))
                                .h(t.s(30.0))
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
                                    this.open_addon_configure_page(url.clone(), cx);
                                }))
                                .child("Yapılandır"),
                        )
                    },
                )
                .child(
                    div()
                        .id(SharedString::from(format!("catalog-install-{idx}")))
                        .h(t.s(30.0))
                        .px(t.s(15.0))
                        .rounded(t.pill_radius())
                        .bg(if installing { t.bg_control } else { t.cta_bg })
                        .border_1()
                        .border_color(if installing {
                            t.border_hairline
                        } else {
                            t.cta_bg
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(t.s(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if installing {
                            t.text_muted
                        } else {
                            t.cta_text
                        })
                        .when(!installing, |btn| {
                            btn.cursor_pointer().hover(move |s| s.bg(cta_hover))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this
                                .addons_installing_urls
                                .contains(&install_url.trim().to_ascii_lowercase())
                            {
                                this.install_catalog_addon(install_url.clone(), cx);
                            }
                        }))
                        .child(if installing { "Kuruluyor..." } else { "Kur" }),
                )
                .into_any_element()
        })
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
            .min_h(t.s(50.0))
            .px(t.s(28.0))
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
            .min_h(t.s(50.0))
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
            .gap(t.s(12.0))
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
        .min_h(t.s(50.0))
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
        .gap(t.s(12.0))
        .child(
            div()
                .flex_1()
                .min_w(t.s(240.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(9.0))
                .child(div().flex_shrink_0().w(px(6.0)).h(px(6.0)).rounded_full().bg(t.accent))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(t.s(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text_primary)
                        .child("Stremio hesabı bağlı değil"),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(t.s(12.0))
                        .text_color(t.text_muted)
                        .truncate()
                        .child(match guest_status_hint {
                            Some(msg) => format!("· {msg}"),
                            None => "· Hesapsız tüm eklentileri kurabilir veya hesabınla eşitleyebilirsin".to_string(),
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
        .min_h(t.s(44.0))
        .flex()
        .flex_row()
        .flex_wrap()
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
        .child(input_bar.min_w(t.s(260.0)))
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
                    "OpenSubtitles v3, TheSubtitleDB, YIFYSubtitles ve Gestdown üzerinden en uyumlu sürümü otomatik yükler",
                    app.config.auto_load_sub,
                    true,
                    t,
                    cx.listener(|this, _, _, cx| {
                        this.update_config(|c| c.auto_load_sub = !c.auto_load_sub, cx);
                    }),
                ))
                .child(render_toggle_row(
                    "tog-auto-play-next-ep",
                    "Otomatik Sonraki Bölüm (10 sn Geri Sayım)",
                    "Dizi bölümü biterken 10 saniyelik geri sayım ile sıradaki bölümü otomatik başlatır",
                    app.config.auto_play_next_episode,
                    true,
                    t,
                    cx.listener(|this, _, _, cx| {
                        this.update_config(
                            |c| c.auto_play_next_episode = !c.auto_play_next_episode,
                            cx,
                        );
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
                ))
                .child(render_toggle_row(
                    "tog-auto-skip-recap",
                    "Özeti Otomatik Atla",
                    "Bölüm başındaki önceki bölüm özeti (Recap) tespit edildiğinde otomatik olarak atlar",
                    app.config.auto_skip_recap,
                    true,
                    t,
                    cx.listener(|this, _, _, cx| {
                        this.update_config(
                            |c| {
                                c.auto_skip_recap = !c.auto_skip_recap;
                                if c.auto_skip_recap {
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
                .flex()
                .flex_col()
                .gap(px(2.0))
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
                ))
                .child(render_toggle_row(
                    "tog-ai-strip-sdh",
                    "SDH / İşitme Engelli Etiketlerini Temizle",
                    "Çeviri öncesi [müzik], (iç çeker) ve konuşmacı etiketlerini temizleyerek hızı ve doğallığı artırır",
                    app.config.ai_sub.strip_sdh,
                    true,
                    t,
                    cx.listener(|this, _, _, cx| {
                        this.update_config(
                            |c| c.ai_sub.strip_sdh = !c.ai_sub.strip_sdh,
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

fn format_settings_update_progress(progress: Option<&UpdateProgress>) -> (String, f32, String) {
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

fn sanitize_runtime_source_label(raw: &str, demo_showcase: bool, fallback: &'static str) -> String {
    let trimmed = raw.trim();
    if demo_showcase
        || trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("Kontrol ediliyor...")
        || trimmed.eq_ignore_ascii_case("Eksik")
        || trimmed.contains('\\')
        || trimmed.contains(":/")
        || trimmed.contains("/Users/")
        || trimmed.contains("/home/")
    {
        return fallback.to_string();
    }
    trimmed.to_string()
}

fn protocol_handler_ui_labels(
    status: &ProtocolHandlerStatus,
) -> (Option<&'static str>, &'static str, bool) {
    match status {
        ProtocolHandlerStatus::RegisteredToSelf => (Some("Aktif"), "Kaldır", true),
        ProtocolHandlerStatus::RegisteredToOther(_) => {
            (Some("Başka Uygulama"), "AetherPlayer Yap", false)
        }
        ProtocolHandlerStatus::NotRegistered => (None, "Etkinleştir", false),
    }
}

fn shortcut_status_ui_labels(
    status: ShortcutStatus,
) -> (&'static str, Option<&'static str>, &'static str) {
    match (status.desktop_exists, status.start_menu_exists) {
        (true, true) => (
            "Masaüstü ve Başlat Menüsü kısayolları oluşturuldu",
            Some("Kurulu"),
            "Yenile",
        ),
        (true, false) => (
            "Masaüstü kısayolu mevcut; Başlat Menüsü kısayolu eklenebilir",
            None,
            "Kısayol Oluştur",
        ),
        (false, true) => (
            "Başlat Menüsü kısayolu mevcut; Masaüstü kısayolu eklenebilir",
            None,
            "Kısayol Oluştur",
        ),
        (false, false) => (
            "Tek tıkla Masaüstü ve Başlat Menüsü'ne AetherPlayer kısayolu ekler",
            None,
            "Kısayol Oluştur",
        ),
    }
}

fn should_show_bootstrap_all_cta(
    health: &RuntimeHealthSnapshot,
    starter_installed: usize,
    starter_total: usize,
) -> bool {
    !health.all_ready() || (starter_total > 0 && starter_installed < starter_total)
}

fn render_settings_backup_system_tab(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let hover_bg = t.bg_surface_hover;
    let cta_hover = t.cta_bg_hover;
    let accent = t.accent;
    let ram_summary = format_ram_cache_summary(app.ram_image_cache_len(cx));
    let disk_summary = format_disk_cache_summary(app.disk_cache_stats.as_ref());

    let update_busy = app.update_check_busy;
    let update_downloading = app.update_downloading;
    let staged_update = app.update_staged.as_ref();
    let avail_release = app.update_available.as_ref().or_else(|| {
        match app.update_check_outcome.as_ref() {
            Some(UpdateCheckOutcome::UpdateAvailable(info)) => Some(info),
            _ => None,
        }
    });
    let show_standard_install_cta = !update_downloading
        && avail_release.is_some_and(|info| {
            staged_update.is_none_or(|staged| staged.version != info.version)
        });
    let fallback_release_url = avail_release
        .map(|r| r.html_url.clone())
        .filter(|u| !u.trim().is_empty())
        .unwrap_or_else(|| GITHUB_RELEASES_URL.to_string());

    div()
        .flex()
        .flex_col()
        .gap(t.s(20.0))
        // 1. Sleek AetherPlayer Brand & Akıllı Güncelleyici Card
        .child(
            div()
                .id("settings-updater-card")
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
                        .gap(t.s(12.0))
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
                                        .min_w_0()
                                        .child(if let Some(logo) = app.brand_logo.clone() {
                                            img(logo)
                                                .w(t.s(44.0))
                                                .h(t.s(44.0))
                                                .rounded(px(11.0))
                                                .flex_shrink_0()
                                                .object_fit(ObjectFit::Cover)
                                                .into_any_element()
                                        } else {
                                            div()
                                                .w(t.s(44.0))
                                                .h(t.s(44.0))
                                                .rounded(px(11.0))
                                                .flex_shrink_0()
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
                                                .min_w_0()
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
                                // Right-aligned Akıllı Güncelleyici controls
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .flex_wrap()
                                        .items_center()
                                        .gap(t.s(8.0))
                                        .when_some(
                                            staged_update.filter(|_| !update_downloading),
                                            |row, staged| {
                                                row.child(
                                                    div()
                                                        .px(t.s(10.0))
                                                        .h(t.s(30.0))
                                                        .rounded(t.pill_radius())
                                                        .bg(t.status_ok_bg)
                                                        .border_1()
                                                        .border_color(t.border_hairline)
                                                        .flex()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(px(6.0))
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
                                                                .child(format!(
                                                                    "v{} İndirildi ve Doğrulandı",
                                                                    staged.version
                                                                )),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .id("settings-apply-staged-update-btn")
                                                        .h(t.s(32.0))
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
                                                            this.apply_ready_staged_update(cx);
                                                        }))
                                                        .child(
                                                            "Yeniden Başlat ve Güncelle (<1 sn)",
                                                        ),
                                                )
                                            },
                                        )
                                        .when(show_standard_install_cta, |row| {
                                            row.child(
                                                div()
                                                    .id("settings-install-update-btn")
                                                    .h(t.s(32.0))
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
                                                        this.start_in_app_update(cx);
                                                    }))
                                                    .child("Şimdi Güncelle"),
                                            )
                                        })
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
                                                .text_color(if update_busy || update_downloading {
                                                    t.text_muted
                                                } else {
                                                    t.text_primary
                                                })
                                                .when(!update_busy && !update_downloading, |btn| {
                                                    btn.cursor_pointer().hover(move |s| s.bg(hover_bg))
                                                })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    if !this.update_check_busy
                                                        && !this.update_downloading
                                                    {
                                                        this.check_for_app_updates(cx);
                                                    }
                                                }))
                                                .child(if update_busy {
                                                    "Denetleniyor..."
                                                } else {
                                                    "Güncellemeleri Denetle"
                                                }),
                                        ),
                                ),
                        )
                        // Live 1-Click Auto-Updater Progress / Error / Status strip
                        .when(update_downloading, |col| {
                            let (phase_text, fill_ratio, stats_text) =
                                format_settings_update_progress(app.update_progress.as_deref());
                            col.child(
                                div()
                                    .id("settings-update-progress-box")
                                    .p(t.s(12.0))
                                    .rounded(px(10.0))
                                    .bg(t.bg_surface)
                                    .border_1()
                                    .border_color(t.border_subtle)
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
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(7.0))
                                                    .child(
                                                        div()
                                                            .w(px(6.0))
                                                            .h(px(6.0))
                                                            .rounded_full()
                                                            .bg(t.accent),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(t.s(12.0))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(t.text_primary)
                                                            .child(phase_text),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(t.s(10.0))
                                                    .child(
                                                        div()
                                                            .text_size(t.s(11.5))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(t.text_secondary)
                                                            .child(stats_text),
                                                    )
                                                    .child(
                                                        div()
                                                            .id("settings-update-cancel-btn")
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
                                                            .hover(move |s| s.bg(hover_bg))
                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                this.cancel_in_app_update(cx);
                                                            }))
                                                            .child("İptal"),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(5.0))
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
                        })
                        .when_some(
                            app.update_error.as_ref().filter(|_| !update_downloading),
                            |col, err_msg| {
                                let gh_url = fallback_release_url.clone();
                                col.child(
                                    div()
                                        .p(t.s(11.0))
                                        .rounded(px(9.0))
                                        .bg(t.status_err_bg)
                                        .border_1()
                                        .border_color(t.border_hairline)
                                        .flex()
                                        .flex_row()
                                        .flex_wrap()
                                        .items_center()
                                        .justify_between()
                                        .gap(t.s(10.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w(t.s(200.0))
                                                .text_size(t.s(12.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(t.status_err)
                                                .child(err_msg.clone()),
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
                                                        .id("settings-update-retry-btn")
                                                        .h(t.s(28.0))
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
                                                        .id("settings-update-gh-fallback")
                                                        .h(t.s(28.0))
                                                        .px(t.s(11.0))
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
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.open_release_download_url(
                                                                    gh_url.clone(),
                                                                    cx,
                                                                );
                                                            },
                                                        ))
                                                        .child("GitHub'dan İndir"),
                                                ),
                                        ),
                                )
                            },
                        )
                        // Clean inline update check status when idle (not downloading and no error)
                        .when(!update_downloading && app.update_error.is_none(), |col| {
                            if let Some(staged) = staged_update {
                                let dl_url = fallback_release_url.clone();
                                col.child(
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
                                                .flex_row()
                                                .items_center()
                                                .gap(px(7.0))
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
                                                        .text_size(t.s(12.0))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(t.text_primary)
                                                        .child(format!(
                                                            "v{} arka planda indirildi ve SHA-256 doğrulandı — tek tıkla <1 sn'de geçiş hazır",
                                                            staged.version
                                                        )),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .id("settings-update-download-link")
                                                .text_size(t.s(11.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(t.text_secondary)
                                                .cursor_pointer()
                                                .hover(move |s| s.text_color(accent).underline())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.open_release_download_url(
                                                        dl_url.clone(),
                                                        cx,
                                                    );
                                                }))
                                                .child("GitHub'dan İndir"),
                                        ),
                                )
                            } else if app.update_silent_staging {
                                col.child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(7.0))
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .w(px(6.0))
                                                .h(px(6.0))
                                                .rounded_full()
                                                .bg(accent),
                                        )
                                        .child(
                                            div()
                                                .text_size(t.s(12.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(t.text_secondary)
                                                .child("Yeni sürüm arka planda sessizce indiriliyor ve doğrulanıyor..."),
                                        ),
                                )
                            } else if let Some(info) = avail_release {
                                let dl_url = fallback_release_url.clone();
                                col.child(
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
                                                        .text_size(t.s(12.0))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(t.text_primary)
                                                        .child(format!(
                                                            "Yeni sürüm hazır: v{}",
                                                            info.version
                                                        )),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .id("settings-update-download-link")
                                                .text_size(t.s(11.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(t.text_secondary)
                                                .cursor_pointer()
                                                .hover(move |s| s.text_color(accent).underline())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.open_release_download_url(
                                                        dl_url.clone(),
                                                        cx,
                                                    );
                                                }))
                                                .child("GitHub'dan İndir"),
                                        ),
                                )
                            } else if let Some(outcome) = app.update_check_outcome.as_ref() {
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
                                    UpdateCheckOutcome::UpdateAvailable(_) => {
                                        div().into_any_element()
                                    }
                                    UpdateCheckOutcome::Unavailable => div()
                                        .text_size(t.s(12.0))
                                        .text_color(t.text_muted)
                                        .child("Şu an kontrol edilemedi")
                                        .into_any_element(),
                                })
                            } else {
                                col
                            }
                        })
                        // Auto-check updates toggle
                        .child(render_toggle_row(
                            "tog-auto-check-updates",
                            "Açılışta Otomatik Güncelleme Kontrolü",
                            "Uygulama açıldığında GitHub Releases üzerinden yeni sürümleri sessizce denetler",
                            app.config.auto_check_updates,
                            true,
                            t,
                            cx.listener(|this, _, _, cx| {
                                this.update_config(
                                    |c| c.auto_check_updates = !c.auto_check_updates,
                                    cx,
                                );
                            }),
                        ))
                        // Pre-stage updates silently in background
                        .child(render_toggle_row(
                            "tog-auto-download-updates",
                            "Güncellemeleri Arka Planda Hazırla",
                            "Yeni sürümleri arka planda indirip SHA-256 doğrulamasını yapar; tek tıkla <1 sn'de güncellersiniz",
                            app.config.auto_download_updates,
                            true,
                            t,
                            cx.listener(|this, _, _, cx| {
                                this.update_config(
                                    |c| c.auto_download_updates = !c.auto_download_updates,
                                    cx,
                                );
                            }),
                        ))
                        // Zero-touch automatic runtime bootstrap toggle
                        .child(render_toggle_row(
                            "tog-auto-bootstrap-runtimes",
                            "Eksik Motorları Otomatik Kur",
                            "Açılışta veya oynatmada eksik libmpv / P2P sunucu / FFmpeg motorlarını sessizce tamamlar",
                            app.config.auto_bootstrap_runtimes,
                            true,
                            t,
                            cx.listener(|this, _, _, cx| {
                                this.update_config(
                                    |c| c.auto_bootstrap_runtimes = !c.auto_bootstrap_runtimes,
                                    cx,
                                );
                            }),
                        )),
                ),
        )
        // 2. Unified "Otomatik Kurulum & Motor Sağlığı" 4-Engine Dashboard + System Integration
        .child(render_runtime_health_dashboard_card(app, t, cx))
        // 3. Görsel Önbelleği (VRAM & Disk) Card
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

fn render_engine_status_tag(
    label: String,
    dot_color: gpui::Rgba,
    text_color: gpui::Rgba,
    t: &ThemeTokens,
) -> AnyElement {
    div()
        .flex_shrink_0()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(dot_color))
        .child(
            div()
                .text_size(t.s(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(text_color)
                .child(label),
        )
        .into_any_element()
}

fn render_runtime_inline_progress(label: String, percent: u8, t: &ThemeTokens) -> AnyElement {
    let pct = percent.min(100);
    let fill = (pct as f32 / 100.0).clamp(0.03, 1.0);
    let status_text = if label.trim().is_empty() {
        format!("Kuruluyor... %{pct}")
    } else {
        format!("{} · %{pct}", label.trim())
    };
    div()
        .pt(px(4.0))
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
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(t.s(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text_secondary)
                        .child(status_text),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(t.s(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_primary)
                        .child(format!("%{pct}")),
                ),
        )
        .child(
            div()
                .w_full()
                .h(px(4.0))
                .rounded_full()
                .bg(t.bg_base)
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(gpui::relative(fill))
                        .rounded_full()
                        .bg(t.accent),
                ),
        )
        .into_any_element()
}

/// Renders the unified "Otomatik Kurulum & Motor Sağlığı" 4-engine dashboard + zero-UAC OS integration footer.
fn render_runtime_health_dashboard_card(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let hover_bg = t.bg_surface_hover;
    let cta_hover = t.cta_bg_hover;
    let text_primary = t.text_primary;
    let accent = t.accent;

    let health = &app.runtime_health;
    let mpv_ready = health.libmpv_ready || app.libmpv_available;
    let server_online = app.server_health.as_ref().map(|h| h.online).unwrap_or(false);
    let server_ready = health.server_binary_ready || server_online;
    let ffmpeg_ready = health.ffmpeg_ready || app.ffmpeg_available;

    let starter_entries: Vec<&AddonCatalogEntry> = app
        .addons_catalog_bundle
        .featured
        .iter()
        .filter(|e| e.starter_pack)
        .collect();
    let (starter_installed, starter_total) = if !starter_entries.is_empty() {
        let installed = starter_entries
            .iter()
            .filter(|e| e.is_installed_in(&app.session.addons))
            .count();
        (installed, starter_entries.len())
    } else {
        (
            health.starter_addons_installed,
            health.starter_addons_total.max(8),
        )
    };
    let starter_complete = starter_total > 0 && starter_installed >= starter_total;
    let starter_missing = !starter_complete;

    let (running_active, running_percent, running_label) = match &app.bootstrap_state {
        FirstRunBootstrapState::Running {
            active,
            percent,
            label,
            ..
        } => (Some(*active), *percent, label.clone()),
        _ => (None, 0, String::new()),
    };
    let is_running = running_active.is_some();
    let is_probing = matches!(app.bootstrap_state, FirstRunBootstrapState::Probing);
    let failed_info = match &app.bootstrap_state {
        FirstRunBootstrapState::Failed { component, message } => {
            Some((*component, message.clone()))
        }
        _ => None,
    };

    let any_missing = should_show_bootstrap_all_cta(health, starter_installed, starter_total);

    let mpv_source = sanitize_runtime_source_label(
        &health.libmpv_source,
        app.demo_showcase,
        "Sistem kurulumu",
    );
    let server_source = sanitize_runtime_source_label(
        &health.server_source,
        app.demo_showcase,
        "Yerel P2P akış motoru",
    );
    let ffmpeg_source = sanitize_runtime_source_label(
        &health.ffmpeg_source,
        app.demo_showcase,
        "Sistem / PATH",
    );

    let mpv_sub = if mpv_ready {
        format!("Hazır · {mpv_source}")
    } else {
        "Donanım hızlandırmalı 4K/HDR oynatma motoru eksik (~54 MB)".to_string()
    };

    let server_sub = if server_online {
        if app.demo_showcase {
            "Çevrimiçi · Yerel P2P akış köprüsü (11470)".to_string()
        } else {
            format!("Çevrimiçi · {server_source} · 127.0.0.1:11470")
        }
    } else if app.server_starting {
        "Yerel akış sunucusu başlatılıyor...".to_string()
    } else if server_ready {
        format!("Hazır (Beklemede) · {server_source}")
    } else {
        "Torrent ve magnet kaynakları için yerel P2P akış sunucusu".to_string()
    };

    let ffmpeg_sub = if ffmpeg_ready {
        if app.demo_showcase {
            "Hazır · Gömülü MKV/MP4 altyazı çıkarma ve AI çeviri köprüsü aktif".to_string()
        } else {
            format!("Hazır · {ffmpeg_source}")
        }
    } else {
        "İsteğe bağlı · Gömülü MKV/MP4 altyazı çıkarma ve AI çeviri köprüsü".to_string()
    };

    let addons_sub = format!(
        "{starter_installed}/{starter_total} Kurulu · Torrentio, Comet, MediaFusion, TMDB, OpenSubtitles v3"
    );

    let (proto_pill, proto_btn_label, proto_ok) =
        protocol_handler_ui_labels(&app.protocol_status);
    let (shortcut_desc, shortcut_pill, shortcut_btn_label) =
        shortcut_status_ui_labels(app.shortcut_status);

    div()
        .id("settings-runtime-health-card")
        .p(t.s(20.0))
        .rounded(t.panel_radius())
        .bg(t.bg_elevated)
        .border_1()
        .border_color(t.border_hairline)
        .flex()
        .flex_col()
        .gap(t.s(14.0))
        // Header: Title + Subtitle + Primary CTA + Yeniden Tara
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
                                .text_size(t.s(14.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_primary)
                                .child("Otomatik Kurulum & Motor Sağlığı"),
                        )
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .text_color(t.text_muted)
                                .child("Video, P2P akış, altyazı ve eklenti motorları tek tıkla otomatik hazırlanır"),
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
                        .child(if is_running {
                            div()
                                .id("settings-bootstrap-cancel-btn")
                                .h(t.s(32.0))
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
                                    this.cancel_runtime_bootstrap(cx);
                                }))
                                .child("Kurulumu İptal Et")
                                .into_any_element()
                        } else if any_missing {
                            div()
                                .id("settings-bootstrap-all-btn")
                                .h(t.s(32.0))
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
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.demo_showcase {
                                        this.bootstrap_all_missing_runtimes(cx);
                                    } else if !this.runtime_health.all_ready() {
                                        this.bootstrap_all_missing_runtimes(cx);
                                        if starter_missing && !this.starter_pack_installing {
                                            this.install_starter_addon_pack(cx);
                                        }
                                    } else if starter_missing && !this.starter_pack_installing {
                                        this.install_starter_addon_pack(cx);
                                    }
                                }))
                                .child("Tüm Eksikleri Otomatik Kur")
                                .into_any_element()
                        } else {
                            div()
                                .h(t.s(30.0))
                                .px(t.s(11.0))
                                .rounded(t.pill_radius())
                                .bg(t.status_ok_bg)
                                .border_1()
                                .border_color(t.border_hairline)
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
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
                                        .child("Tüm Motorlar Hazır"),
                                )
                                .into_any_element()
                        })
                        .child(
                            div()
                                .id("settings-runtime-rescan-btn")
                                .h(t.s(32.0))
                                .px(t.s(13.0))
                                .rounded(t.pill_radius())
                                .bg(t.bg_surface)
                                .border_1()
                                .border_color(t.border_subtle)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(t.s(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if is_probing {
                                    t.text_muted
                                } else {
                                    t.text_primary
                                })
                                .when(!is_probing, |btn| {
                                    btn.cursor_pointer().hover(move |s| s.bg(hover_bg))
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.refresh_runtime_health_async(cx);
                                }))
                                .child(if is_probing {
                                    "Taranıyor..."
                                } else {
                                    "Yeniden Tara"
                                }),
                        ),
                ),
        )
        // Optional failed bootstrap callout with direct retry
        .when_some(failed_info, |card, (comp, err_msg)| {
            card.child(
                div()
                    .p(t.s(11.0))
                    .rounded(px(9.0))
                    .bg(t.status_err_bg)
                    .border_1()
                    .border_color(t.border_hairline)
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(t.s(10.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(t.s(200.0))
                            .text_size(t.s(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.status_err)
                            .child(format!("{}: {err_msg}", comp.label_tr())),
                    )
                    .child(
                        div()
                            .id("settings-bootstrap-retry-btn")
                            .h(t.s(28.0))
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
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.bootstrap_single_runtime(comp, false, cx);
                            }))
                            .child("Tekrar Dene"),
                    ),
            )
        })
        // 4 Clean Hairline Runtime Rows
        .child(
            div()
                .flex()
                .flex_col()
                // Row 1: Video Motoru (libmpv)
                .child(
                    div()
                        .pt(t.s(12.0))
                        .pb(t.s(12.0))
                        .border_t_1()
                        .border_color(t.border_hairline)
                        .flex()
                        .flex_col()
                        .gap(t.s(6.0))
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
                                        .min_w(t.s(220.0))
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .text_size(t.s(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(t.text_primary)
                                                .child("Video Motoru (libmpv)"),
                                        )
                                        .child(
                                            div()
                                                .text_size(t.s(11.0))
                                                .text_color(t.text_muted)
                                                .truncate()
                                                .child(mpv_sub),
                                        ),
                                )
                                .child(if running_active == Some(RuntimeComponent::Libmpv) {
                                    render_engine_status_tag(
                                        format!("Kuruluyor %{running_percent}"),
                                        t.accent,
                                        t.text_primary,
                                        t,
                                    )
                                } else if mpv_ready {
                                    render_engine_status_tag(
                                        "Hazır".to_string(),
                                        t.status_ok,
                                        t.text_secondary,
                                        t,
                                    )
                                } else {
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(t.s(10.0))
                                        .child(render_engine_status_tag(
                                            "Eksik".to_string(),
                                            t.status_warn,
                                            t.status_warn,
                                            t,
                                        ))
                                        .child(
                                            div()
                                                .id("settings-runtime-install-libmpv")
                                                .h(t.s(28.0))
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
                                                    this.bootstrap_single_runtime(
                                                        RuntimeComponent::Libmpv,
                                                        false,
                                                        cx,
                                                    );
                                                }))
                                                .child("Otomatik Kur"),
                                        )
                                        .into_any_element()
                                }),
                        )
                        .when(running_active == Some(RuntimeComponent::Libmpv), |row| {
                            row.child(render_runtime_inline_progress(
                                running_label.clone(),
                                running_percent,
                                t,
                            ))
                        })
                        .when(
                            !mpv_ready && running_active != Some(RuntimeComponent::Libmpv),
                            |row| {
                                row.child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .flex_wrap()
                                        .items_center()
                                        .gap(t.s(14.0))
                                        .child(
                                            div()
                                                .id("settings-libmpv-download")
                                                .text_size(t.s(11.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(t.text_secondary)
                                                .cursor_pointer()
                                                .hover(move |s| s.text_color(accent).underline())
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.open_libmpv_download_page(cx);
                                                }))
                                                .child("Manuel İndir"),
                                        )
                                        .child(
                                            div()
                                                .id("settings-libmpv-open-dir")
                                                .text_size(t.s(11.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(t.text_muted)
                                                .cursor_pointer()
                                                .hover(move |s| {
                                                    s.text_color(text_primary).underline()
                                                })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.open_app_install_dir(cx);
                                                }))
                                                .child("Uygulama Klasörünü Aç"),
                                        ),
                                )
                            },
                        ),
                )
                // Row 2: P2P Akış Sunucusu (11470)
                .child(
                    div()
                        .pt(t.s(12.0))
                        .pb(t.s(12.0))
                        .border_t_1()
                        .border_color(t.border_hairline)
                        .flex()
                        .flex_col()
                        .gap(t.s(6.0))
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
                                        .min_w(t.s(220.0))
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .text_size(t.s(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(t.text_primary)
                                                .child("P2P Akış Sunucusu (11470)"),
                                        )
                                        .child(
                                            div()
                                                .text_size(t.s(11.0))
                                                .text_color(t.text_muted)
                                                .truncate()
                                                .child(server_sub),
                                        ),
                                )
                                .child(
                                    if running_active == Some(RuntimeComponent::StreamingServer) {
                                        render_engine_status_tag(
                                            format!("Kuruluyor %{running_percent}"),
                                            t.accent,
                                            t.text_primary,
                                            t,
                                        )
                                    } else if server_online {
                                        render_engine_status_tag(
                                            "Çevrimiçi".to_string(),
                                            t.status_ok,
                                            t.status_ok,
                                            t,
                                        )
                                    } else if app.server_starting {
                                        render_engine_status_tag(
                                            "Başlatılıyor...".to_string(),
                                            t.status_warn,
                                            t.text_secondary,
                                            t,
                                        )
                                    } else if server_ready {
                                        div()
                                            .flex_shrink_0()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(t.s(10.0))
                                            .child(render_engine_status_tag(
                                                "Hazır (Beklemede)".to_string(),
                                                t.status_ok,
                                                t.text_secondary,
                                                t,
                                            ))
                                            .child(
                                                div()
                                                    .id("settings-runtime-start-server")
                                                    .h(t.s(28.0))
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
                                                        this.ensure_streaming_server_ready_interactive(
                                                            cx,
                                                        );
                                                    }))
                                                    .child("Başlat"),
                                            )
                                            .into_any_element()
                                    } else {
                                        div()
                                            .flex_shrink_0()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(t.s(10.0))
                                            .child(render_engine_status_tag(
                                                "Eksik".to_string(),
                                                t.status_warn,
                                                t.status_warn,
                                                t,
                                            ))
                                            .child(
                                                div()
                                                    .id("settings-runtime-install-server")
                                                    .h(t.s(28.0))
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
                                                        this.bootstrap_single_runtime(
                                                            RuntimeComponent::StreamingServer,
                                                            false,
                                                            cx,
                                                        );
                                                    }))
                                                    .child("Otomatik Kur"),
                                            )
                                            .into_any_element()
                                    },
                                ),
                        )
                        .when(
                            running_active == Some(RuntimeComponent::StreamingServer),
                            |row| {
                                row.child(render_runtime_inline_progress(
                                    running_label.clone(),
                                    running_percent,
                                    t,
                                ))
                            },
                        ),
                )
                // Row 3: Altyazı / FFmpeg
                .child(
                    div()
                        .pt(t.s(12.0))
                        .pb(t.s(12.0))
                        .border_t_1()
                        .border_color(t.border_hairline)
                        .flex()
                        .flex_col()
                        .gap(t.s(6.0))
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
                                        .min_w(t.s(220.0))
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .text_size(t.s(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(t.text_primary)
                                                .child("Altyazı / FFmpeg"),
                                        )
                                        .child(
                                            div()
                                                .text_size(t.s(11.0))
                                                .text_color(t.text_muted)
                                                .truncate()
                                                .child(ffmpeg_sub),
                                        ),
                                )
                                .child(if running_active == Some(RuntimeComponent::Ffmpeg) {
                                    render_engine_status_tag(
                                        format!("Kuruluyor %{running_percent}"),
                                        t.accent,
                                        t.text_primary,
                                        t,
                                    )
                                } else if ffmpeg_ready {
                                    render_engine_status_tag(
                                        "Hazır".to_string(),
                                        t.status_ok,
                                        t.text_secondary,
                                        t,
                                    )
                                } else {
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(t.s(10.0))
                                        .child(render_engine_status_tag(
                                            "İsteğe Bağlı · Eksik".to_string(),
                                            t.status_warn,
                                            t.text_muted,
                                            t,
                                        ))
                                        .child(
                                            div()
                                                .id("settings-runtime-install-ffmpeg")
                                                .h(t.s(28.0))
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
                                                    this.bootstrap_single_runtime(
                                                        RuntimeComponent::Ffmpeg,
                                                        false,
                                                        cx,
                                                    );
                                                }))
                                                .child("Otomatik Kur"),
                                        )
                                        .into_any_element()
                                }),
                        )
                        .when(running_active == Some(RuntimeComponent::Ffmpeg), |row| {
                            row.child(render_runtime_inline_progress(
                                running_label.clone(),
                                running_percent,
                                t,
                            ))
                        }),
                )
                // Row 4: Ücretsiz Eklenti Paketi
                .child(
                    div()
                        .pt(t.s(12.0))
                        .pb(t.s(4.0))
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
                                .flex_1()
                                .min_w(t.s(220.0))
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(t.s(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_primary)
                                        .child("Ücretsiz Eklenti Paketi"),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(11.0))
                                        .text_color(t.text_muted)
                                        .truncate()
                                        .child(addons_sub),
                                ),
                        )
                        .child(if app.starter_pack_installing {
                            render_engine_status_tag(
                                "Kuruluyor...".to_string(),
                                t.accent,
                                t.text_primary,
                                t,
                            )
                        } else if starter_complete {
                            div()
                                .flex_shrink_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(8.0))
                                .child(
                                    div()
                                        .text_size(t.s(11.0))
                                        .text_color(t.text_muted)
                                        .child(format!("{starter_installed}/{starter_total} Kurulu")),
                                )
                                .child(render_engine_status_tag(
                                    "Hazır".to_string(),
                                    t.status_ok,
                                    t.status_ok,
                                    t,
                                ))
                                .into_any_element()
                        } else {
                            div()
                                .flex_shrink_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(10.0))
                                .child(render_engine_status_tag(
                                    format!("{starter_installed}/{starter_total} Kurulu"),
                                    t.status_warn,
                                    t.text_secondary,
                                    t,
                                ))
                                .child(
                                    div()
                                        .id("settings-runtime-install-addons")
                                        .h(t.s(28.0))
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
                                            if this.demo_showcase {
                                                this.bootstrap_all_missing_runtimes(cx);
                                            } else if !this.starter_pack_installing {
                                                this.install_starter_addon_pack(cx);
                                            }
                                        }))
                                        .child("Eksikleri Kur"),
                                )
                                .into_any_element()
                        }),
                ),
        )
        // System Integration Footer (hairline separated, zero UAC)
        .child(
            div()
                .pt(t.s(14.0))
                .border_t_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_col()
                .gap(t.s(12.0))
                .child(
                    div()
                        .text_size(t.s(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_muted)
                        .child("SİSTEM ENTEGRASYONU · YÖNETİCİ İZNİ GEREKTİRMEZ"),
                )
                // Row A: stremio:// Protocol Handler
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
                                        .text_size(t.s(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_primary)
                                        .child("stremio:// Bağlantılarını AetherPlayer ile Aç"),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(11.0))
                                        .text_color(t.text_muted)
                                        .child("Tarayıcıdaki eklenti kurulum linklerine (Torrentio, Comet, SubDL vb.) tıkladığınızda AetherPlayer otomatik kurar"),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(8.0))
                                .when_some(proto_pill, |row, pill_lbl| {
                                    row.child(
                                        div()
                                            .h(t.s(26.0))
                                            .px(t.s(9.0))
                                            .rounded(t.pill_radius())
                                            .bg(if proto_ok {
                                                t.status_ok_bg
                                            } else {
                                                t.status_warn_bg
                                            })
                                            .border_1()
                                            .border_color(t.border_hairline)
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(5.0))
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .w(px(6.0))
                                                    .h(px(6.0))
                                                    .rounded_full()
                                                    .bg(if proto_ok {
                                                        t.status_ok
                                                    } else {
                                                        t.status_warn
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .text_size(t.s(11.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(if proto_ok {
                                                        t.status_ok
                                                    } else {
                                                        t.status_warn
                                                    })
                                                    .child(pill_lbl),
                                            ),
                                    )
                                })
                                .child(
                                    div()
                                        .id("settings-protocol-toggle-btn")
                                        .h(t.s(28.0))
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
                                            this.toggle_stremio_protocol_handler(cx);
                                        }))
                                        .child(proto_btn_label),
                                ),
                        ),
                )
                // Row B: Desktop & Start Menu Shortcuts
                .child(
                    div()
                        .pt(t.s(12.0))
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
                                .flex_1()
                                .min_w(t.s(240.0))
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(t.s(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_primary)
                                        .child("Masaüstü & Başlat Menüsü Kısayolu"),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(11.0))
                                        .text_color(t.text_muted)
                                        .child(shortcut_desc),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(8.0))
                                .when_some(shortcut_pill, |row, pill_lbl| {
                                    row.child(
                                        div()
                                            .h(t.s(26.0))
                                            .px(t.s(9.0))
                                            .rounded(t.pill_radius())
                                            .bg(t.status_ok_bg)
                                            .border_1()
                                            .border_color(t.border_hairline)
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(5.0))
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
                                                    .text_size(t.s(11.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(t.status_ok)
                                                    .child(pill_lbl),
                                            ),
                                    )
                                })
                                .child(
                                    div()
                                        .id("settings-shortcuts-action-btn")
                                        .h(t.s(28.0))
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
                                            this.create_windows_shortcuts_action(cx);
                                        }))
                                        .child(shortcut_btn_label),
                                ),
                        ),
                ),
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
    use super::{
        addon_entry_micro_tags, addon_monogram, format_disk_cache_summary, format_ram_cache_summary,
        format_settings_update_progress, is_raster_logo_url, protocol_handler_ui_labels,
        sanitize_runtime_source_label, settings_tab_slug, shortcut_status_ui_labels,
        should_show_bootstrap_all_cta,
    };
    use crate::app::SettingsTab;
    use crate::core::runtime_bootstrap::RuntimeHealthSnapshot;
    use crate::core::updater::UpdateProgress;
    use crate::core::win_integration::{ProtocolHandlerStatus, ShortcutStatus};
    use std::path::PathBuf;
    use std::sync::atomic::Ordering;

    #[test]
    fn settings_cache_summaries_format_cleanly() {
        assert_eq!(format_ram_cache_summary(42), "42 / 160 poster");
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

    #[test]
    fn addon_logo_monogram_and_micro_tags_behave_cleanly() {
        assert_eq!(addon_monogram("Torrentio"), "TO");
        assert_eq!(addon_monogram("OpenSubtitles v3"), "OV");
        assert_eq!(addon_monogram("TMDB Addon"), "TA");
        assert!(is_raster_logo_url("https://example.com/logo.png"));
        assert!(!is_raster_logo_url("https://example.com/logo.svg?v=2"));
        assert!(!is_raster_logo_url("javascript:alert(1)"));

        let tags = addon_entry_micro_tags(
            &["stream".into(), "subtitles".into(), "catalog".into()],
            &["movie".into(), "series".into(), "anime".into()],
        );
        assert_eq!(tags, vec!["Akış", "Altyazı", "Katalog", "Film", "Dizi", "Anime"]);

        let prog = UpdateProgress::new(20 * 1024 * 1024);
        prog.downloaded_bytes
            .store(10 * 1024 * 1024, Ordering::Relaxed);
        prog.set_phase("Doğrulanıyor...");
        let (phase, fill, stats) = format_settings_update_progress(Some(&prog));
        assert_eq!(phase, "Doğrulanıyor...");
        assert!((fill - 0.5).abs() < 0.02);
        assert_eq!(stats, "50% · 10.0 / 20.0 MB");
    }

    #[test]
    fn runtime_dashboard_helpers_enforce_zero_pii_and_exact_states() {
        assert_eq!(
            sanitize_runtime_source_label("Sistem / Stremio", false, "Sistem"),
            "Sistem / Stremio"
        );
        assert_eq!(
            sanitize_runtime_source_label(
                concat!("C:\\", "Users\\alice\\AppData\\libmpv-2.dll"),
                false,
                "Sistem"
            ),
            "Sistem"
        );
        assert_eq!(
            sanitize_runtime_source_label("AetherPlayer Otomatik Kurulum", true, "Sistem kurulumu"),
            "Sistem kurulumu"
        );
        assert_eq!(
            sanitize_runtime_source_label("Kontrol ediliyor...", false, "Yerel"),
            "Yerel"
        );

        assert_eq!(
            protocol_handler_ui_labels(&ProtocolHandlerStatus::RegisteredToSelf),
            (Some("Aktif"), "Kaldır", true)
        );
        assert_eq!(
            protocol_handler_ui_labels(&ProtocolHandlerStatus::RegisteredToOther(
                concat!("C:\\", "Users\\secret\\Stremio\\stremio.exe").to_string()
            )),
            (Some("Başka Uygulama"), "AetherPlayer Yap", false)
        );
        assert_eq!(
            protocol_handler_ui_labels(&ProtocolHandlerStatus::NotRegistered),
            (None, "Etkinleştir", false)
        );

        let (_, pill_both, btn_both) = shortcut_status_ui_labels(ShortcutStatus {
            desktop_exists: true,
            start_menu_exists: true,
        });
        assert_eq!(pill_both, Some("Kurulu"));
        assert_eq!(btn_both, "Yenile");

        let (_, pill_none, btn_none) = shortcut_status_ui_labels(ShortcutStatus::default());
        assert_eq!(pill_none, None);
        assert_eq!(btn_none, "Kısayol Oluştur");

        let ready_health = RuntimeHealthSnapshot {
            libmpv_ready: true,
            server_binary_ready: true,
            ffmpeg_ready: true,
            starter_addons_installed: 8,
            starter_addons_total: 8,
            ..Default::default()
        };
        assert!(!should_show_bootstrap_all_cta(&ready_health, 8, 8));
        assert!(should_show_bootstrap_all_cta(&ready_health, 6, 8));

        let missing_health = RuntimeHealthSnapshot {
            libmpv_ready: false,
            server_binary_ready: true,
            ffmpeg_ready: true,
            ..Default::default()
        };
        assert!(should_show_bootstrap_all_cta(&missing_health, 8, 8));
    }
}
