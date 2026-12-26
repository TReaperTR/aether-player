use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight, MouseButton, SharedString};

use crate::api::discover::DiscoverTheme;
use crate::app::{AetherApp, OpenDropdown, Route, SettingsTab};
use crate::core::config::{ThemeId, UiScale};
use crate::core::library::LibraryFilterTab;
use crate::ui::theme::ThemeTokens;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteAction {
    Navigate(Route),
    OpenSettingsTab(SettingsTab),
    OpenDownloadsFolder,
    OpenLibraryStats,
    CheckForUpdates,
    ToggleAlwaysOnTop,
    OpenDiscoverTheme(DiscoverTheme),
    SetTheme(ThemeId),
    SetScale(UiScale),
    OpenCollection(String),
    OpenDetail { media_type: String, id: String },
    RunHealthScan,
    SyncStremio,
    RandomDiscoverPick,
    ToggleSubtitleStudio,
    ToggleXRay,
    ExportBackup,
    SearchCatalog(String),
}

#[derive(Debug, Clone)]
pub struct PaletteItem {
    pub title: String,
    pub category: &'static str,
    pub subtitle: String,
    pub action: PaletteAction,
}

/// Case-folds Turkish strings cleanly for palette matching (strips combining dot from `İ`).
fn fold_palette_text(raw: &str) -> String {
    raw.to_lowercase()
        .chars()
        .filter(|&c| c != '\u{0307}')
        .collect()
}

/// Builds static primary navigation route commands.
fn build_primary_route_items() -> Vec<PaletteItem> {
    let routes = [
        ("Ana Sayfa", "Sinema vitrini, Top 10 ve öne çıkanlar", Route::Home),
        ("Keşfet", "Ruh hali şeridi ve çok boyutlu katalog filtreleri", Route::Discover),
        ("Yayın Takvimi", "Takip ettiğin dizilerin yeni ve yaklaşan bölümleri", Route::Calendar),
        ("Arama", "Çok kaynaklı canlı film, dizi ve IMDb araması", Route::Search),
        ("Kütüphane", "Stremio bulut senkronizasyonu ve özel listeler", Route::Library),
        ("İndirilenler", "Çevrimdışı filmler, diziler ve hazır Türkçe altyazılar", Route::Downloads),
        ("Eklentiler", "Sağlık taraması ve Stremio eklenti yönetimi", Route::Addons),
        ("Ayarlar", "Temalar, ölçek, oynatma ve yedekleme", Route::Settings),
    ];
    routes
        .into_iter()
        .map(|(title, sub, route)| PaletteItem {
            title: title.to_string(),
            category: "Gezinme",
            subtitle: sub.to_string(),
            action: PaletteAction::Navigate(route),
        })
        .collect()
}

/// Builds static searchable settings, window, stats, updater, and quick theme discovery commands.
fn build_quick_shortcut_items() -> Vec<PaletteItem> {
    vec![
        PaletteItem {
            title: "İzleme İstatistikleri".to_string(),
            category: "Kütüphane",
            subtitle: "Toplam izleme süresi, tür dağılımı ve kişisel puan özeti".to_string(),
            action: PaletteAction::OpenLibraryStats,
        },
        PaletteItem {
            title: "İndirme Klasörünü Aç".to_string(),
            category: "İndirilenler",
            subtitle: "Çevrimdışı video ve altyazı klasörünü Windows Gezgini'nde aç".to_string(),
            action: PaletteAction::OpenDownloadsFolder,
        },
        PaletteItem {
            title: "Güncellemeleri Kontrol Et".to_string(),
            category: "Sistem",
            subtitle: "GitHub Releases üzerinden yeni AetherPlayer sürümünü denetle".to_string(),
            action: PaletteAction::CheckForUpdates,
        },
        PaletteItem {
            title: "AI Altyazı Ayarları".to_string(),
            category: "Ayarlar",
            subtitle: "AI sağlayıcı, model, API anahtarı ve çeviri tonu".to_string(),
            action: PaletteAction::OpenSettingsTab(SettingsTab::AiSubtitles),
        },
        PaletteItem {
            title: "Görünüm & Tema Ayarları".to_string(),
            category: "Ayarlar",
            subtitle: "Sinema teması, arayüz ölçeği ve fragman gecikmesi".to_string(),
            action: PaletteAction::OpenSettingsTab(SettingsTab::Appearance),
        },
        PaletteItem {
            title: "Oynatma & GPU Ayarları".to_string(),
            category: "Ayarlar",
            subtitle: "Kaynak profili, Debrid, GPU shader, X-Ray ve İntro Atla".to_string(),
            action: PaletteAction::OpenSettingsTab(SettingsTab::PlaybackGpu),
        },
        PaletteItem {
            title: "Yedek & Önbellek Ayarları".to_string(),
            category: "Ayarlar",
            subtitle: "VRAM/disk önbelleği, libmpv/FFmpeg ve JSON yedekleme".to_string(),
            action: PaletteAction::OpenSettingsTab(SettingsTab::BackupSystem),
        },
        PaletteItem {
            title: "Her Zaman Üstte Aç / Kapat".to_string(),
            category: "Pencere",
            subtitle: "Pencereyi diğer uygulamaların üzerinde sabit tut (T)".to_string(),
            action: PaletteAction::ToggleAlwaysOnTop,
        },
        PaletteItem {
            title: "Post-Apokaliptik Keşfet".to_string(),
            category: "Keşfet",
            subtitle: "IMDb Gelişmiş · Post-Apokaliptik film ve diziler".to_string(),
            action: PaletteAction::OpenDiscoverTheme(DiscoverTheme::PostApocalyptic),
        },
        PaletteItem {
            title: "Siberpunk & YZ Keşfet".to_string(),
            category: "Keşfet",
            subtitle: "IMDb Gelişmiş · Siberpunk ve yapay zeka yapımları".to_string(),
            action: PaletteAction::OpenDiscoverTheme(DiscoverTheme::CyberpunkAi),
        },
        PaletteItem {
            title: "Zaman Yolculuğu Keşfet".to_string(),
            category: "Keşfet",
            subtitle: "IMDb Gelişmiş · Zaman yolculuğu film ve dizileri".to_string(),
            action: PaletteAction::OpenDiscoverTheme(DiscoverTheme::TimeTravel),
        },
        PaletteItem {
            title: "Psikolojik Gerilim Keşfet".to_string(),
            category: "Keşfet",
            subtitle: "IMDb Gelişmiş · Psikolojik gerilim yapımları".to_string(),
            action: PaletteAction::OpenDiscoverTheme(DiscoverTheme::PsychThriller),
        },
    ]
}

/// Builds the live filtered list of Command Palette entries for instant keyboard navigation.
pub fn build_palette_items(app: &AetherApp) -> Vec<PaletteItem> {
    let q = fold_palette_text(app.palette_query.trim());
    let mut items = Vec::new();

    // 1. Primary Routes
    items.extend(build_primary_route_items());

    // 2. Direct Settings Tabs, Window Pin & Theme Discovery Jumps
    items.extend(build_quick_shortcut_items());

    // 3. Quick Actions
    items.push(PaletteItem {
        title: "Ne İzlesem? (Rastgele Öner)".to_string(),
        category: "Keşfet",
        subtitle: "Keşfet ekranında yüksek puanlı akıllı öneri aç".to_string(),
        action: PaletteAction::RandomDiscoverPick,
    });
    if app.session.is_authenticated() {
        items.push(PaletteItem {
            title: "Stremio Kütüphanesini ve Eklentileri Yenile".to_string(),
            category: "Eylem",
            subtitle: "Stremio bulutundan son izlenenleri ve listeyi çek".to_string(),
            action: PaletteAction::SyncStremio,
        });
    }
    items.push(PaletteItem {
        title: "Eklenti Sağlık Taramasını Başlat".to_string(),
        category: "Eylem",
        subtitle: "Tüm eklenti manifestlerini paralel test et".to_string(),
        action: PaletteAction::RunHealthScan,
    });
    items.push(PaletteItem {
        title: "Apple Altyazı Stüdyosunu Aç / Kapat".to_string(),
        category: "Oynatıcı",
        subtitle: "Otomatik eşleştirme, senkron, TR çeviri ve çift altyazı".to_string(),
        action: PaletteAction::ToggleSubtitleStudio,
    });
    items.push(PaletteItem {
        title: "X-Ray Panelini Aç / Kapat".to_string(),
        category: "Oynatıcı",
        subtitle: "Oyuncular, GPU FPS ve aktif shader telemetrisi".to_string(),
        action: PaletteAction::ToggleXRay,
    });
    items.push(PaletteItem {
        title: "Yedeği Dışa Aktar (.json)".to_string(),
        category: "Eylem",
        subtitle: "Ayarlar ve kütüphaneyi gizlilik korumalı kaydet".to_string(),
        action: PaletteAction::ExportBackup,
    });

    // 3. All 5 Live Themes
    for &tid in ThemeId::ALL {
        let (name, desc, _, _, _) = ThemeTokens::swatch_meta(tid);
        items.push(PaletteItem {
            title: format!("Tema: {name}"),
            category: "Tema",
            subtitle: desc.to_string(),
            action: PaletteAction::SetTheme(tid),
        });
    }

    // 4. All 4 UI Scales
    for &sc in UiScale::ALL {
        items.push(PaletteItem {
            title: format!("Ölçek: {}", sc.label_tr()),
            category: "Görünüm",
            subtitle: format!("Arayüz büyütme oranı {:.0}%", sc.factor() * 100.0),
            action: PaletteAction::SetScale(sc),
        });
    }

    // 5. Library Collections
    for col in &app.library.collections {
        items.push(PaletteItem {
            title: format!("Liste: {}", col.name),
            category: "Kütüphane",
            subtitle: "Özel koleksiyonu Kütüphane ekranında aç".to_string(),
            action: PaletteAction::OpenCollection(col.id.clone()),
        });
    }

    // 6. Tracked Library Titles & Loaded Catalog Matches
    for entry in app.library.entries.values().take(20) {
        items.push(PaletteItem {
            title: entry.title.clone(),
            category: "Kütüphane",
            subtitle: entry
                .status
                .map(|s| s.label_tr().to_string())
                .unwrap_or_else(|| entry.media_type.clone()),
            action: PaletteAction::OpenDetail {
                media_type: entry.media_type.clone(),
                id: entry.id.clone(),
            },
        });
    }

    if !q.is_empty() {
        for meta in app
            .home_bundle
            .trending_movies
            .iter()
            .chain(app.home_bundle.popular_series.iter())
        {
            if fold_palette_text(&meta.name).contains(&q) {
                items.push(PaletteItem {
                    title: meta.name.clone(),
                    category: if meta.media_type == "series" {
                        "Dizi"
                    } else {
                        "Film"
                    },
                    subtitle: meta
                        .imdb_rating
                        .as_ref()
                        .map(|r| format!("IMDb {r}"))
                        .unwrap_or_else(|| "Cinemeta".to_string()),
                    action: PaletteAction::OpenDetail {
                        media_type: meta.media_type.clone(),
                        id: meta.id.clone(),
                    },
                });
            }
        }
    }

    let mut filtered: Vec<PaletteItem> = if q.is_empty() {
        items
    } else {
        items
            .into_iter()
            .filter(|item| {
                fold_palette_text(&item.title).contains(&q)
                    || fold_palette_text(item.category).contains(&q)
                    || fold_palette_text(&item.subtitle).contains(&q)
            })
            .collect()
    };

    if !q.is_empty() {
        filtered.push(PaletteItem {
            title: format!("Arama Merkezi'nde \"{}\" ara", app.palette_query.trim()),
            category: "Arama",
            subtitle: "Çok kaynaklı canlı film ve dizi araması başlat".to_string(),
            action: PaletteAction::SearchCatalog(app.palette_query.trim().to_string()),
        });
    }

    filtered.truncate(14);
    filtered
}

/// Executes a selected Command Palette action on `AetherApp`.
pub fn execute_palette_action(
    app: &mut AetherApp,
    action: PaletteAction,
    cx: &mut Context<AetherApp>,
) {
    app.close_palette(cx);
    match action {
        PaletteAction::Navigate(route) => app.navigate(route, cx),
        PaletteAction::OpenSettingsTab(tab) => app.open_settings_tab(tab, cx),
        PaletteAction::OpenDownloadsFolder => app.open_downloads_folder_action(cx),
        PaletteAction::OpenLibraryStats => {
            app.navigate(Route::Library, cx);
            app.open_dropdown = OpenDropdown::LibraryStatsModal;
            cx.notify();
        }
        PaletteAction::CheckForUpdates => {
            app.open_settings_tab(SettingsTab::BackupSystem, cx);
            app.check_for_app_updates(cx);
        }
        PaletteAction::ToggleAlwaysOnTop => app.toggle_always_on_top(cx),
        PaletteAction::OpenDiscoverTheme(theme) => {
            app.open_discover_theme_preset(theme, "all", cx);
        }
        PaletteAction::SetTheme(tid) => app.set_theme(tid, cx),
        PaletteAction::SetScale(sc) => app.set_scale(sc, cx),
        PaletteAction::OpenCollection(col_id) => {
            app.library_filter.tab = LibraryFilterTab::All;
            app.library_filter.collection_id = Some(col_id);
            app.navigate(Route::Library, cx);
        }
        PaletteAction::OpenDetail { media_type, id } => app.open_detail(media_type, id, cx),
        PaletteAction::RunHealthScan => {
            app.navigate(Route::Addons, cx);
            app.run_addon_health_scan(cx);
        }
        PaletteAction::SyncStremio => {
            app.sync_stremio_account(cx);
        }
        PaletteAction::RandomDiscoverPick => {
            app.navigate(Route::Discover, cx);
            app.roll_discover_random_pick(cx);
        }
        PaletteAction::ToggleSubtitleStudio => {
            app.player_bar_expanded = true;
            app.sub_studio_open = !app.sub_studio_open;
            if app.sub_studio_open {
                app.xray_open = false;
            }
            cx.notify();
        }
        PaletteAction::ToggleXRay => {
            app.player_bar_expanded = true;
            app.xray_open = !app.xray_open;
            if app.xray_open {
                app.sub_studio_open = false;
            }
            cx.notify();
        }
        PaletteAction::ExportBackup => app.export_backup(cx),
        PaletteAction::SearchCatalog(query) => {
            app.run_quick_search(query, cx);
        }
    }
}

/// Renders the floating Spotlight-style `Ctrl+K` Command Palette overlay when open.
pub fn render_command_palette(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> Option<AnyElement> {
    if !app.palette_open {
        return None;
    }

    let items = build_palette_items(app);
    let selected = if items.is_empty() {
        0
    } else {
        app.palette_selected.min(items.len() - 1)
    };
    let hover_bg = t.bg_surface_hover;

    Some(
        div()
            .id("cmd-palette-backdrop")
            .absolute()
            .inset_0()
            .bg(t.bg_scrim)
            .occlude()
            .flex()
            .justify_center()
            .items_start()
            .pt(t.s(84.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| {
                    cx.stop_propagation();
                }),
            )
            .on_scroll(cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
            }))
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.close_palette(cx);
            }))
            .child(
                div()
                    .id("cmd-palette-card")
                    .w(t.s(600.0))
                    .max_w(gpui::relative(0.92))
                    .rounded(t.panel_radius())
                    .bg(t.bg_glass)
                    .border_1()
                    .border_color(t.border_strong)
                    .shadow(t.modal_shadow())
                    .overflow_hidden()
                    .occlude()
                    .flex()
                    .flex_col()
                    // Stop backdrop click-through and scroll bleed on card surface
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| {
                            cx.stop_propagation();
                        }),
                    )
                    .on_scroll(cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }))
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }))
                    // Search header
                    .child(
                        div()
                            .px(t.s(18.0))
                            .py(t.s(14.0))
                            .border_b_1()
                            .border_color(t.border_subtle)
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(t.s(10.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(t.s(15.0))
                                    .text_color(if app.palette_query.is_empty() {
                                        t.text_muted
                                    } else {
                                        t.text_primary
                                    })
                                    .truncate()
                                    .child(if app.palette_query.is_empty() {
                                        "Sayfa, tema, liste veya film ara...|".to_string()
                                    } else {
                                        format!("{}|", app.palette_query)
                                    }),
                            )
                            .child(
                                div()
                                    .px(px(8.0))
                                    .py(px(3.0))
                                    .rounded(px(5.0))
                                    .bg(t.bg_surface)
                                    .text_size(t.s(10.0))
                                    .text_color(t.text_muted)
                                    .child("ESC"),
                            ),
                    )
                    // Results list
                    .child(
                        div()
                            .id("cmd-palette-list")
                            .max_h(t.s(380.0))
                            .overflow_y_scroll()
                            .p(t.s(8.0))
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .children(items.into_iter().enumerate().map(|(idx, item)| {
                                let is_sel = idx == selected;
                                let action = item.action.clone();
                                div()
                                    .id(SharedString::from(format!("cmd-item-{idx}")))
                                    .px(t.s(12.0))
                                    .py(t.s(9.0))
                                    .rounded(t.button_radius())
                                    .bg(if is_sel {
                                        t.bg_surface_hover
                                    } else {
                                        gpui::rgba(0x00000000)
                                    })
                                    .border_1()
                                    .border_color(if is_sel {
                                        t.border_strong
                                    } else {
                                        gpui::rgba(0x00000000)
                                    })
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(t.s(12.0))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        execute_palette_action(this, action.clone(), cx);
                                    }))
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
                                                    .font_weight(if is_sel {
                                                        FontWeight::SEMIBOLD
                                                    } else {
                                                        FontWeight::MEDIUM
                                                    })
                                                    .text_color(t.text_primary)
                                                    .truncate()
                                                    .child(item.title),
                                            )
                                            .child(
                                                div()
                                                    .text_size(t.s(11.0))
                                                    .text_color(t.text_muted)
                                                    .truncate()
                                                    .child(item.subtitle),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .px(t.s(8.0))
                                            .py(px(2.0))
                                            .rounded(t.pill_radius())
                                            .bg(t.bg_surface)
                                            .text_size(t.s(10.0))
                                            .text_color(t.text_secondary)
                                            .child(item.category),
                                    )
                            })),
                    )
                    // Footer hint
                    .child(
                        div()
                            .px(t.s(16.0))
                            .py(t.s(8.0))
                            .border_t_1()
                            .border_color(t.border_subtle)
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .text_size(t.s(10.5))
                            .text_color(t.text_muted)
                            .child("Yukarı / Aşağı ile seçin · Enter ile çalıştırın")
                            .child("Ctrl+K"),
                    ),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::{
        build_primary_route_items, build_quick_shortcut_items, fold_palette_text, PaletteAction,
    };
    use crate::api::discover::DiscoverTheme;
    use crate::app::{Route, SettingsTab};

    #[test]
    fn command_palette_includes_all_settings_pin_and_theme_shortcuts() {
        let routes = build_primary_route_items();
        assert!(
            routes
                .iter()
                .any(|item| item.title == "Yayın Takvimi"
                    && item.action == PaletteAction::Navigate(Route::Calendar)),
            "missing command palette route item: Yayın Takvimi"
        );
        assert!(
            routes
                .iter()
                .any(|item| item.title == "İndirilenler"
                    && item.action == PaletteAction::Navigate(Route::Downloads)),
            "missing command palette route item: İndirilenler"
        );

        let shortcuts = build_quick_shortcut_items();
        let expected = [
            ("İzleme İstatistikleri", PaletteAction::OpenLibraryStats),
            ("İndirme Klasörünü Aç", PaletteAction::OpenDownloadsFolder),
            ("Güncellemeleri Kontrol Et", PaletteAction::CheckForUpdates),
            ("AI Altyazı Ayarları", PaletteAction::OpenSettingsTab(SettingsTab::AiSubtitles)),
            ("Görünüm & Tema Ayarları", PaletteAction::OpenSettingsTab(SettingsTab::Appearance)),
            ("Oynatma & GPU Ayarları", PaletteAction::OpenSettingsTab(SettingsTab::PlaybackGpu)),
            ("Yedek & Önbellek Ayarları", PaletteAction::OpenSettingsTab(SettingsTab::BackupSystem)),
            ("Her Zaman Üstte Aç / Kapat", PaletteAction::ToggleAlwaysOnTop),
            ("Post-Apokaliptik Keşfet", PaletteAction::OpenDiscoverTheme(DiscoverTheme::PostApocalyptic)),
            ("Siberpunk & YZ Keşfet", PaletteAction::OpenDiscoverTheme(DiscoverTheme::CyberpunkAi)),
            ("Zaman Yolculuğu Keşfet", PaletteAction::OpenDiscoverTheme(DiscoverTheme::TimeTravel)),
            ("Psikolojik Gerilim Keşfet", PaletteAction::OpenDiscoverTheme(DiscoverTheme::PsychThriller)),
        ];

        for (title, action) in expected {
            assert!(
                shortcuts
                    .iter()
                    .any(|item| item.title == title && item.action == action),
                "missing command palette item: {title}"
            );
        }
    }

    #[test]
    fn turkish_palette_search_folding_matches_dotted_i_cleanly() {
        assert_eq!(fold_palette_text("İntro"), "intro");
        assert_eq!(fold_palette_text("AI Altyazı"), "ai altyazı");
        assert_eq!(
            fold_palette_text("İzleme İstatistikleri"),
            "izleme istatistikleri"
        );
        assert!(fold_palette_text("Yayın Takvimi").contains(&fold_palette_text("takvim")));
        assert!(
            fold_palette_text("Güncellemeleri Kontrol Et").contains(&fold_palette_text("güncel"))
        );
        assert!(fold_palette_text("Psikolojik Gerilim Keşfet").contains(&fold_palette_text("psikolojik")));
    }
}
