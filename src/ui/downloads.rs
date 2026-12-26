use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    div, img, prelude::*, px, rgba, AnyElement, Context, FontWeight, ObjectFit, ScrollEvent,
    SharedString,
};

use crate::app::{AetherApp, DownloadsFilterTab};
use crate::core::downloads::{
    format_bytes_human, format_eta_tr, format_speed_human, DownloadItem, DownloadLiveMetrics,
    DownloadStatus, DownloadSubtitleStatus,
};
use crate::core::library::LibraryEntry;
use crate::core::translate::decode_html_entities;
use crate::ui::theme::ThemeTokens;
use crate::ui::{
    icon_close, icon_download, icon_folder, icon_nav_downloads, icon_pause, icon_play_solid,
    icon_trash, render_text_tab,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SubtitlePillTone {
    Emerald,
    Amber,
    Muted,
}

fn subtitle_pill_spec(status: &DownloadSubtitleStatus) -> (&'static str, SubtitlePillTone) {
    match status {
        DownloadSubtitleStatus::ReadyTr { .. } => ("TR Altyazı Hazır", SubtitlePillTone::Emerald),
        DownloadSubtitleStatus::ReadyAiTr { .. } => ("AI TR Altyazı", SubtitlePillTone::Emerald),
        DownloadSubtitleStatus::ReadyEnOnly => ("Yalnızca EN", SubtitlePillTone::Amber),
        DownloadSubtitleStatus::Missing => ("Altyazı Yok", SubtitlePillTone::Muted),
        DownloadSubtitleStatus::Pending => ("Altyazı Hazırlanıyor", SubtitlePillTone::Muted),
    }
}

/// Redacts local user filesystem paths in `--demo-showcase` mode for strict zero-PII hygiene.
fn format_download_folder_display(raw_path: &str, demo_showcase: bool) -> String {
    if demo_showcase {
        return "Videolar / AetherPlayer".to_string();
    }
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        "Videolar / AetherPlayer".to_string()
    } else {
        trimmed.to_string()
    }
}

fn item_matches_filter(item: &DownloadItem, filter: DownloadsFilterTab) -> bool {
    match filter {
        DownloadsFilterTab::All => true,
        DownloadsFilterTab::Movies => !item.is_series(),
        DownloadsFilterTab::Series => item.is_series(),
    }
}

fn queue_sort_rank(status: &DownloadStatus) -> u8 {
    match status {
        DownloadStatus::Downloading => 0,
        DownloadStatus::SubtitlePreparing => 1,
        DownloadStatus::Resolving => 2,
        DownloadStatus::Queued => 3,
        DownloadStatus::Paused => 4,
        DownloadStatus::Failed(_) => 5,
        DownloadStatus::Completed => 6,
    }
}

/// Returns `(progress_ratio, is_watched)` for a completed download using `LibraryEntry`.
fn completed_watch_progress(item: &DownloadItem, entry: Option<&LibraryEntry>) -> (Option<f32>, bool) {
    let Some(entry) = entry else {
        return (None, false);
    };
    if let (Some(s), Some(e)) = (item.season, item.episode) {
        if s > 0 && e > 0 {
            if entry.is_episode_watched(s, e) {
                return (Some(1.0), true);
            }
            if entry.last_season == Some(s) && entry.last_episode_num == Some(e) {
                let ratio = entry.progress_ratio().clamp(0.0, 1.0);
                if ratio > 0.02 && ratio < 0.96 {
                    return (Some(ratio), false);
                }
            }
            return (None, false);
        }
    }
    if entry.flagged_watched {
        return (Some(1.0), true);
    }
    let ratio = entry.progress_ratio().clamp(0.0, 1.0);
    if ratio > 0.02 && ratio < 0.96 {
        (Some(ratio), false)
    } else {
        (None, false)
    }
}

fn completed_disk_bytes(item: &DownloadItem) -> u64 {
    if !item.video_filename.trim().is_empty() {
        if let Ok(meta) = std::fs::metadata(item.video_path()) {
            if meta.is_file() && meta.len() > 0 {
                return meta.len();
            }
        }
    }
    item.total_bytes
        .filter(|&b| b > 0)
        .unwrap_or(item.downloaded_bytes)
}

fn format_queue_telemetry_line(
    item: &DownloadItem,
    live: Option<&DownloadLiveMetrics>,
    progress: f32,
) -> String {
    let pct = (progress * 100.0).round().clamp(0.0, 100.0) as u8;
    let downloaded = live
        .map(|m| {
            if item.status.is_active() {
                m.downloaded_bytes()
            } else {
                item.downloaded_bytes.max(m.downloaded_bytes())
            }
        })
        .unwrap_or(item.downloaded_bytes);
    let total = live
        .and_then(|m| m.total_bytes())
        .or(item.total_bytes)
        .filter(|&b| b > 0);

    let mut parts: Vec<String> = Vec::with_capacity(5);
    parts.push(format!("%{pct}"));

    if let Some(tot) = total {
        parts.push(format!(
            "{} / {}",
            format_bytes_human(downloaded),
            format_bytes_human(tot)
        ));
    } else if downloaded > 0 {
        parts.push(format_bytes_human(downloaded));
    }

    if item.status.is_active() {
        if let Some(m) = live {
            let speed = m.speed_bps();
            if speed > 0 {
                parts.push(format_speed_human(speed));
            }
            if let Some(eta) = m.eta_secs() {
                parts.push(format_eta_tr(eta));
            }
            let peers = m.peers();
            if peers > 0 {
                parts.push(format!("{peers} eş"));
            }
        }
    }

    parts.join(" · ")
}

fn format_queue_subtitle_note(
    item: &DownloadItem,
    live: Option<&DownloadLiveMetrics>,
) -> Option<String> {
    let ai_pct = live.map(DownloadLiveMetrics::sub_ai_pct).unwrap_or(0);
    if ai_pct > 0 && ai_pct < 100 {
        return Some(format!("AI TR Altyazı %{ai_pct}"));
    }
    if matches!(item.status, DownloadStatus::SubtitlePreparing) {
        return Some("Altyazı hazırlanıyor...".to_string());
    }
    match &item.subtitle_status {
        DownloadSubtitleStatus::Pending => None,
        other => Some(other.badge_label_tr().to_string()),
    }
}

fn render_download_thumbnail(
    local_poster: Option<PathBuf>,
    remote_url: Option<String>,
    w: gpui::Pixels,
    h: gpui::Pixels,
    watch_progress: Option<f32>,
    t: &ThemeTokens,
) -> AnyElement {
    let fallback_bg = t.bg_surface;
    let icon_color = t.text_muted;
    let icon_sz = t.s(18.0);

    let placeholder = move || {
        div()
            .size_full()
            .bg(fallback_bg)
            .flex()
            .items_center()
            .justify_center()
            .child(icon_download(icon_sz, icon_color))
            .into_any_element()
    };

    let artwork: AnyElement = if let Some(path) = local_poster {
        img(path)
            .size_full()
            .object_fit(ObjectFit::Cover)
            .with_loading(placeholder)
            .with_fallback(placeholder)
            .into_any_element()
    } else if let Some(url) = remote_url.filter(|u| !u.trim().is_empty()) {
        img(url)
            .size_full()
            .object_fit(ObjectFit::Cover)
            .with_loading(placeholder)
            .with_fallback(placeholder)
            .into_any_element()
    } else {
        placeholder()
    };

    div()
        .relative()
        .flex_shrink_0()
        .w(w)
        .h(h)
        .rounded(px(8.0))
        .bg(t.bg_surface)
        .border_1()
        .border_color(t.border_hairline)
        .overflow_hidden()
        .child(artwork)
        .when_some(watch_progress, |el, ratio| {
            let clamped = ratio.clamp(0.0, 1.0);
            el.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(3.0))
                    .bg(rgba(0x00000088))
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative(clamped))
                            .bg(if clamped >= 0.99 {
                                t.status_ok
                            } else {
                                t.accent
                            }),
                    ),
            )
        })
        .into_any_element()
}

/// Renders the Flagship Offline Downloads panel (`Route::Downloads`):
/// - Responsive `1280px` wrap-safe header with storage summary, zero-PII demo folder label,
///   `Tümü | Filmler | Diziler` tabs, `Klasör Seç`, `Klasörü Aç`, and conditional `Tümünü Devam Ettir`
/// - `Aktif Kuyruk` section with live progress, speed, ETA, subtitle/AI status, Pause/Resume/Retry/Cancel
/// - `Çevrimdışı Kütüphane` section with 100%-offline local artwork, disk size, watch progress hairline,
///   semantic subtitle pills, pure-white `Çevrimdışı İzle`, `Altyazı Yenile / AI Çevir`, and `Sil`
pub fn render_downloads(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let all_items = &app.downloads.items;
    let total_count = all_items.len();
    let movies_count = all_items.iter().filter(|i| !i.is_series()).count();
    let series_count = all_items.iter().filter(|i| i.is_series()).count();
    let paused_count = app.downloads.paused_count();

    let used_str = format_bytes_human(app.downloads.total_used_bytes());
    let free_str = app
        .download_free_bytes
        .map(format_bytes_human)
        .unwrap_or_else(|| "Hesaplanıyor...".to_string());
    let raw_dir = app.download_dir_display();
    let folder_display = format_download_folder_display(&raw_dir, app.demo_showcase);
    let storage_line = format!("Kullanılan: {used_str} · Boş Alan: {free_str}");

    let mut queue_items: Vec<&DownloadItem> = all_items
        .iter()
        .filter(|i| !i.status.is_completed() && item_matches_filter(i, app.downloads_filter))
        .collect();
    queue_items.sort_by(|a, b| {
        queue_sort_rank(&a.status)
            .cmp(&queue_sort_rank(&b.status))
            .then_with(|| b.created_at.cmp(&a.created_at))
    });

    let mut completed_items: Vec<&DownloadItem> = all_items
        .iter()
        .filter(|i| i.status.is_completed() && item_matches_filter(i, app.downloads_filter))
        .collect();
    completed_items.sort_by(|a, b| {
        b.completed_at
            .unwrap_or(b.created_at)
            .cmp(&a.completed_at.unwrap_or(a.created_at))
    });

    let hover_control = t.bg_control_hover;
    let border_strong = t.border_strong;
    let text_primary = t.text_primary;
    let cta_hover = t.cta_bg_hover;

    div()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        // 1. Sticky 1280px Wrap-Safe Header
        .child(
            div()
                .flex_shrink_0()
                .w_full()
                .px(t.s(28.0))
                .pt(t.s(18.0))
                .pb(t.s(12.0))
                .border_b_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_col()
                .gap(t.s(12.0))
                // Top Row: Title + Storage Summary on left, Folder & Resume controls on right
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_x(t.s(16.0))
                        .gap_y(t.s(10.0))
                        .child(
                            div()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_baseline()
                                        .gap(t.s(10.0))
                                        .child(
                                            div()
                                                .text_size(t.s(20.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.text_primary)
                                                .child("İndirilenler"),
                                        )
                                        .child(
                                            div()
                                                .text_size(t.s(12.0))
                                                .text_color(t.text_muted)
                                                .child(storage_line),
                                        ),
                                )
                                .child(
                                    div()
                                        .max_w(t.s(560.0))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(icon_folder(t.s(11.5), t.text_muted))
                                        .child(
                                            div()
                                                .text_size(t.s(11.5))
                                                .text_color(t.text_muted)
                                                .truncate()
                                                .child(folder_display),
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
                                .when(paused_count > 0, |row| {
                                    row.child(
                                        div()
                                            .id("dl-resume-all-btn")
                                            .h(t.s(34.0))
                                            .px(t.s(14.0))
                                            .rounded(t.pill_radius())
                                            .bg(t.cta_bg)
                                            .text_color(t.cta_text)
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .text_size(t.s(12.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(cta_hover))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.resume_all_paused_downloads(cx);
                                            }))
                                            .child(icon_play_solid(t.s(10.0), t.cta_text))
                                            .child("Tümünü Devam Ettir"),
                                    )
                                })
                                .child(
                                    div()
                                        .id("dl-pick-folder-btn")
                                        .h(t.s(34.0))
                                        .px(t.s(12.0))
                                        .rounded(px(8.0))
                                        .bg(t.bg_control)
                                        .border_1()
                                        .border_color(t.border_subtle)
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .text_size(t.s(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_secondary)
                                        .cursor_pointer()
                                        .hover(move |s| {
                                            s.bg(hover_control)
                                                .border_color(border_strong)
                                                .text_color(text_primary)
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.pick_download_folder_action(cx);
                                        }))
                                        .child(icon_folder(t.s(12.5), t.text_secondary))
                                        .child("Klasör Seç"),
                                )
                                .child(
                                    div()
                                        .id("dl-open-folder-btn")
                                        .h(t.s(34.0))
                                        .px(t.s(12.0))
                                        .rounded(px(8.0))
                                        .bg(t.bg_control)
                                        .border_1()
                                        .border_color(t.border_subtle)
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .text_size(t.s(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_secondary)
                                        .cursor_pointer()
                                        .hover(move |s| {
                                            s.bg(hover_control)
                                                .border_color(border_strong)
                                                .text_color(text_primary)
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.open_downloads_folder_action(cx);
                                        }))
                                        .child(icon_folder(t.s(12.5), t.text_secondary))
                                        .child("Klasörü Aç"),
                                ),
                        ),
                )
                // Filter Tabs Row: Tümü | Filmler | Diziler
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(t.s(16.0))
                        .children(DownloadsFilterTab::ALL.iter().copied().map(|tab| {
                            let active = app.downloads_filter == tab;
                            let cnt = match tab {
                                DownloadsFilterTab::All => total_count,
                                DownloadsFilterTab::Movies => movies_count,
                                DownloadsFilterTab::Series => series_count,
                            };
                            render_text_tab(
                                format!("dl-tab-{:?}", tab),
                                tab.label_tr(),
                                (cnt > 0).then_some(cnt),
                                active,
                                t,
                                move |this, _, _, cx| {
                                    this.set_downloads_filter(tab, cx);
                                },
                                cx,
                            )
                        })),
                ),
        )
        // 2. Smooth-Scrolling Content Body
        .child(
            div()
                .id("downloads-scroll-root")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .track_scroll(app.downloads_scroll.handle())
                .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                    if this.downloads_scroll.on_vertical_wheel(ev) {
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
                        .pt(t.s(22.0))
                        .pb(t.s(56.0))
                        .flex()
                        .flex_col()
                        .gap(t.s(28.0))
                        .child(if total_count == 0 {
                            render_downloads_empty_state(t)
                        } else if queue_items.is_empty() && completed_items.is_empty() {
                            render_downloads_filtered_empty(app.downloads_filter, t, cx)
                        } else {
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .gap(t.s(28.0))
                                // Aktif Kuyruk (Active / Paused / Failed)
                                .when(!queue_items.is_empty(), |col| {
                                    col.child(
                                        div()
                                            .w_full()
                                            .flex()
                                            .flex_col()
                                            .gap(t.s(12.0))
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_row()
                                                    .items_baseline()
                                                    .gap(t.s(8.0))
                                                    .child(
                                                        div()
                                                            .text_size(t.s(16.0))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(t.text_primary)
                                                            .child("Aktif Kuyruk"),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(t.s(12.0))
                                                            .text_color(t.text_muted)
                                                            .child(queue_items.len().to_string()),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .w_full()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(t.s(10.0))
                                                    .children(queue_items.iter().enumerate().map(
                                                        |(idx, item)| {
                                                            let metrics = app
                                                                .download_metrics_for(&item.id)
                                                                .map(Arc::as_ref);
                                                            render_queue_item_row(
                                                                idx, item, metrics, t, cx,
                                                            )
                                                        },
                                                    )),
                                            ),
                                    )
                                })
                                // Çevrimdışı Kütüphane (Completed)
                                .when(!completed_items.is_empty(), |col| {
                                    col.child(
                                        div()
                                            .w_full()
                                            .flex()
                                            .flex_col()
                                            .gap(t.s(12.0))
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_row()
                                                    .items_baseline()
                                                    .gap(t.s(8.0))
                                                    .child(
                                                        div()
                                                            .text_size(t.s(16.0))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(t.text_primary)
                                                            .child("Çevrimdışı Kütüphane"),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(t.s(12.0))
                                                            .text_color(t.text_muted)
                                                            .child(
                                                                completed_items.len().to_string(),
                                                            ),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .w_full()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(t.s(10.0))
                                                    .children(
                                                        completed_items.iter().enumerate().map(
                                                            |(idx, item)| {
                                                                let lib_entry =
                                                                    app.library.get(&item.imdb_id);
                                                                render_completed_item_row(
                                                                    idx, item, lib_entry, t, cx,
                                                                )
                                                            },
                                                        ),
                                                    ),
                                            ),
                                    )
                                })
                                .into_any_element()
                        }),
                ),
        )
        .into_any_element()
}

fn render_downloads_empty_state(t: &ThemeTokens) -> AnyElement {
    div()
        .w_full()
        .py(t.s(76.0))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(t.s(12.0))
        .child(
            div()
                .w(t.s(54.0))
                .h(t.s(54.0))
                .rounded_full()
                .bg(t.bg_elevated)
                .border_1()
                .border_color(t.border_hairline)
                .flex()
                .items_center()
                .justify_center()
                .child(icon_nav_downloads(t.s(22.0), t.text_muted)),
        )
        .child(
            div()
                .text_size(t.s(16.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.text_primary)
                .child("Çevrimdışı Kütüphaneniz Boş"),
        )
        .child(
            div()
                .max_w(t.s(540.0))
                .text_center()
                .text_size(t.s(13.0))
                .line_height(t.s(20.0))
                .text_color(t.text_muted)
                .child("Henüz çevrimdışı indirme yok — herhangi bir film veya bölümde 'İndir' butonuna basarak internet olmadan Türkçe altyazılı izleyebilirsiniz"),
        )
        .into_any_element()
}

fn render_downloads_filtered_empty(
    filter: DownloadsFilterTab,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let hover_control = t.bg_control_hover;
    let text_primary = t.text_primary;
    let label = match filter {
        DownloadsFilterTab::Movies => "İndirilmiş veya kuyrukta bekleyen film bulunmuyor.",
        DownloadsFilterTab::Series => "İndirilmiş veya kuyrukta bekleyen dizi bölümü bulunmuyor.",
        DownloadsFilterTab::All => "Henüz çevrimdışı indirme yok.",
    };

    div()
        .w_full()
        .py(t.s(64.0))
        .flex()
        .flex_col()
        .items_center()
        .gap(t.s(12.0))
        .child(
            div()
                .text_size(t.s(14.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text_secondary)
                .child(label),
        )
        .child(
            div()
                .id("dl-reset-filter-btn")
                .h(t.s(34.0))
                .px(t.s(16.0))
                .rounded(t.pill_radius())
                .bg(t.bg_control)
                .border_1()
                .border_color(t.border_subtle)
                .flex()
                .items_center()
                .text_size(t.s(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text_secondary)
                .cursor_pointer()
                .hover(move |s| s.bg(hover_control).text_color(text_primary))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_downloads_filter(DownloadsFilterTab::All, cx);
                }))
                .child("Tümünü Göster"),
        )
        .into_any_element()
}

/// Active / Paused / Failed download row with live progress bar, transfer speed, ETA,
/// subtitle / AI percentage, and Pause / Resume / Retry / Cancel controls.
fn render_queue_item_row(
    idx: usize,
    item: &DownloadItem,
    live: Option<&DownloadLiveMetrics>,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let progress = item.progress_fraction(live).clamp(0.0, 1.0);
    let telemetry_line = format_queue_telemetry_line(item, live, progress);
    let sub_note = format_queue_subtitle_note(item, live);
    let title = decode_html_entities(item.title.trim());
    let ep_tag = item.episode_tag();
    let ep_title = item
        .episode_title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(decode_html_entities);

    let local_poster = item.poster_path().filter(|p| p.is_file());
    let status_dot = if item.status.is_active() {
        t.accent
    } else if item.status.is_paused() {
        t.status_warn
    } else {
        t.status_err
    };
    let bar_fill_color = if item.status.is_active() {
        t.accent
    } else if item.status.is_paused() {
        t.text_muted
    } else {
        t.status_err
    };
    let failed_reason = match &item.status {
        DownloadStatus::Failed(msg) => {
            let trimmed = msg.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        _ => None,
    };

    let mut spec_parts: Vec<String> = Vec::new();
    let quality = item.quality_label.trim();
    if !quality.is_empty() {
        spec_parts.push(quality.to_string());
    }
    if let Some(sub) = sub_note {
        spec_parts.push(sub);
    }
    let spec_line = spec_parts.join(" · ");

    let id_primary = item.id.clone();
    let id_cancel = item.id.clone();
    let is_active = item.status.is_active();
    let is_paused = item.status.is_paused();
    let is_failed = item.status.is_failed();

    let hover_control = t.bg_control_hover;
    let border_strong = t.border_strong;
    let text_primary = t.text_primary;
    let cta_hover = t.cta_bg_hover;
    let err_bg = t.status_err_bg;
    let err_color = t.status_err;

    div()
        .id(SharedString::from(format!("dl-queue-row-{idx}-{}", item.id)))
        .w_full()
        .p(t.s(14.0))
        .rounded(t.card_radius())
        .bg(t.bg_elevated)
        .border_1()
        .border_color(if is_active {
            t.border_subtle
        } else {
            t.border_hairline
        })
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(t.s(14.0))
        // Left: Poster/Still + Title + Live Telemetry + Progress Bar
        .child(
            div()
                .flex_1()
                .min_w(t.s(300.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(14.0))
                .child(render_download_thumbnail(
                    local_poster,
                    item.remote_poster_url.clone(),
                    t.s(64.0),
                    t.s(92.0),
                    None,
                    t,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        // Title + S/E + status label
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap(t.s(7.0))
                                .child(
                                    div()
                                        .text_size(t.s(14.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_primary)
                                        .truncate()
                                        .child(title),
                                )
                                .when_some(ep_tag, |row, tag| {
                                    row.child(
                                        div()
                                            .flex_shrink_0()
                                            .px(px(6.0))
                                            .py(px(1.5))
                                            .rounded(px(5.0))
                                            .bg(t.bg_control)
                                            .border_1()
                                            .border_color(t.border_hairline)
                                            .text_size(t.s(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.text_secondary)
                                            .child(tag),
                                    )
                                })
                                .when_some(ep_title, |row, et| {
                                    row.child(
                                        div()
                                            .text_size(t.s(12.0))
                                            .text_color(t.text_secondary)
                                            .truncate()
                                            .child(et),
                                    )
                                })
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(
                                            div()
                                                .w(px(6.0))
                                                .h(px(6.0))
                                                .rounded_full()
                                                .bg(status_dot),
                                        )
                                        .child(
                                            div()
                                                .text_size(t.s(11.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(if is_failed {
                                                    t.status_err
                                                } else {
                                                    t.text_secondary
                                                })
                                                .child(item.status.label_tr()),
                                        ),
                                ),
                        )
                        // Quality/Spec + Subtitle Status/AI %
                        .when(!spec_line.is_empty(), |col| {
                            col.child(
                                div()
                                    .text_size(t.s(11.5))
                                    .text_color(t.text_muted)
                                    .truncate()
                                    .child(spec_line),
                            )
                        })
                        // Hairline Live Progress Bar
                        .child(
                            div()
                                .w_full()
                                .h(px(4.0))
                                .rounded_full()
                                .bg(rgba(0xffffff14))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(gpui::relative(progress))
                                        .rounded_full()
                                        .bg(bar_fill_color),
                                ),
                        )
                        // Telemetry Line (%, Bytes, Speed, ETA)
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_secondary)
                                .truncate()
                                .child(telemetry_line),
                        )
                        // Failure reason when Failed
                        .when_some(failed_reason, |col, reason| {
                            col.child(
                                div()
                                    .text_size(t.s(11.0))
                                    .text_color(t.status_err)
                                    .truncate()
                                    .child(reason),
                            )
                        }),
                ),
        )
        // Right: Pause / Resume / Retry + Cancel
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(t.s(8.0))
                .when(is_active, |row| {
                    let id = id_primary.clone();
                    row.child(
                        div()
                            .id(SharedString::from(format!("dl-pause-{idx}-{}", item.id)))
                            .h(t.s(34.0))
                            .px(t.s(13.0))
                            .rounded(t.pill_radius())
                            .bg(t.bg_control)
                            .border_1()
                            .border_color(t.border_subtle)
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .text_size(t.s(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_primary)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_control).border_color(border_strong))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pause_download(&id, cx);
                            }))
                            .child(icon_pause(t.s(11.0), t.text_primary))
                            .child("Duraklat"),
                    )
                })
                .when(is_paused, |row| {
                    let id = id_primary.clone();
                    row.child(
                        div()
                            .id(SharedString::from(format!("dl-resume-{idx}-{}", item.id)))
                            .h(t.s(34.0))
                            .px(t.s(14.0))
                            .rounded(t.pill_radius())
                            .bg(t.cta_bg)
                            .text_color(t.cta_text)
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .text_size(t.s(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(move |s| s.bg(cta_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.resume_download(&id, cx);
                            }))
                            .child(icon_play_solid(t.s(10.0), t.cta_text))
                            .child("Devam Et"),
                    )
                })
                .when(is_failed, |row| {
                    let id = id_primary.clone();
                    row.child(
                        div()
                            .id(SharedString::from(format!("dl-retry-{idx}-{}", item.id)))
                            .h(t.s(34.0))
                            .px(t.s(14.0))
                            .rounded(t.pill_radius())
                            .bg(t.cta_bg)
                            .text_color(t.cta_text)
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .text_size(t.s(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(move |s| s.bg(cta_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.resume_download(&id, cx);
                            }))
                            .child(icon_play_solid(t.s(10.0), t.cta_text))
                            .child("Tekrar Dene"),
                    )
                })
                .child(
                    div()
                        .id(SharedString::from(format!("dl-cancel-{idx}-{}", item.id)))
                        .h(t.s(34.0))
                        .px(t.s(12.0))
                        .rounded(t.pill_radius())
                        .bg(t.bg_control)
                        .border_1()
                        .border_color(t.border_hairline)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .text_size(t.s(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text_secondary)
                        .cursor_pointer()
                        .hover(move |s| s.bg(err_bg).text_color(err_color).border_color(err_color.alpha(0.35)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.cancel_download(&id_cancel, cx);
                        }))
                        .child(icon_close(t.s(10.0), text_primary.alpha(0.75)))
                        .child("İptal"),
                ),
        )
        .into_any_element()
}

/// Completed offline library card with 100%-offline local `<id>.jpg` poster/still, S/E badge,
/// quality + exact disk size, watch progress hairline from `app.library`, semantic subtitle pill,
/// pure-white `Çevrimdışı İzle`, `Altyazı Yenile / AI Çevir`, and `Sil`.
fn render_completed_item_row(
    idx: usize,
    item: &DownloadItem,
    lib_entry: Option<&LibraryEntry>,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let title = decode_html_entities(item.title.trim());
    let ep_tag = item.episode_tag();
    let ep_title = item
        .episode_title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(decode_html_entities);

    let local_poster = item.poster_path().filter(|p| p.is_file());
    let (watch_progress, is_watched) = completed_watch_progress(item, lib_entry);
    let disk_size = format_bytes_human(completed_disk_bytes(item));

    let mut meta_parts: Vec<String> = Vec::new();
    let quality = item.quality_label.trim();
    if !quality.is_empty() {
        meta_parts.push(quality.to_string());
    }
    meta_parts.push(disk_size);
    if is_watched {
        meta_parts.push("İzlendi".to_string());
    } else if let Some(ratio) = watch_progress {
        meta_parts.push(format!("%{:.0} izlendi", ratio * 100.0));
    }
    let meta_line = meta_parts.join(" · ");

    let (sub_label, sub_tone) = subtitle_pill_spec(&item.subtitle_status);
    let (sub_fg, sub_bg, sub_border) = match sub_tone {
        SubtitlePillTone::Emerald => (t.status_ok, t.status_ok_bg, t.status_ok.alpha(0.35)),
        SubtitlePillTone::Amber => (t.status_warn, t.status_warn_bg, t.status_warn.alpha(0.35)),
        SubtitlePillTone::Muted => (t.text_muted, t.bg_control, t.border_hairline),
    };

    let id_play = item.id.clone();
    let id_refresh_sub = item.id.clone();
    let id_delete = item.id.clone();
    let detail_mt = item.media_type.clone();
    let detail_id = item.imdb_id.clone();

    let cta_hover = t.cta_bg_hover;
    let hover_control = t.bg_control_hover;
    let border_strong = t.border_strong;
    let text_primary = t.text_primary;
    let err_bg = t.status_err_bg;
    let err_color = t.status_err;

    div()
        .id(SharedString::from(format!("dl-done-row-{idx}-{}", item.id)))
        .w_full()
        .p(t.s(14.0))
        .rounded(t.card_radius())
        .bg(t.bg_elevated)
        .border_1()
        .border_color(t.border_hairline)
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(t.s(14.0))
        // Left: 100%-offline local poster/still + title + S/E + quality/size + subtitle pill
        .child(
            div()
                .flex_1()
                .min_w(t.s(280.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(14.0))
                .child(render_download_thumbnail(
                    local_poster,
                    item.remote_poster_url.clone(),
                    t.s(68.0),
                    t.s(98.0),
                    watch_progress,
                    t,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(px(5.0))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap(t.s(7.0))
                                .child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "dl-done-title-{idx}-{}",
                                            item.id
                                        )))
                                        .text_size(t.s(14.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_primary)
                                        .truncate()
                                        .cursor_pointer()
                                        .hover(|s| s.underline())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_detail(
                                                detail_mt.clone(),
                                                detail_id.clone(),
                                                cx,
                                            );
                                        }))
                                        .child(title),
                                )
                                .when_some(ep_tag, |row, tag| {
                                    row.child(
                                        div()
                                            .flex_shrink_0()
                                            .px(px(6.0))
                                            .py(px(1.5))
                                            .rounded(px(5.0))
                                            .bg(t.bg_control)
                                            .border_1()
                                            .border_color(t.border_hairline)
                                            .text_size(t.s(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.text_secondary)
                                            .child(tag),
                                    )
                                })
                                .when_some(ep_title, |row, et| {
                                    row.child(
                                        div()
                                            .text_size(t.s(12.0))
                                            .text_color(t.text_secondary)
                                            .truncate()
                                            .child(et),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .text_size(t.s(12.0))
                                .text_color(t.text_muted)
                                .truncate()
                                .child(meta_line),
                        )
                        // Clear semantic subtitle pill
                        .child(
                            div()
                                .h(t.s(22.0))
                                .px(t.s(9.0))
                                .rounded(t.pill_radius())
                                .bg(sub_bg)
                                .border_1()
                                .border_color(sub_border)
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .w(px(5.0))
                                        .h(px(5.0))
                                        .rounded_full()
                                        .bg(sub_fg),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(sub_fg)
                                        .child(sub_label),
                                ),
                        ),
                ),
        )
        // Right: Primary Çevrimdışı İzle + Altyazı Yenile / AI Çevir + Sil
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
                        .id(SharedString::from(format!("dl-play-offline-{idx}-{}", item.id)))
                        .h(t.s(36.0))
                        .px(t.s(16.0))
                        .rounded(t.pill_radius())
                        .bg(t.cta_bg)
                        .text_color(t.cta_text)
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(7.0))
                        .text_size(t.s(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .hover(move |s| s.bg(cta_hover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.play_offline_download(id_play.clone(), cx);
                        }))
                        .child(icon_play_solid(t.s(10.5), t.cta_text))
                        .child("Çevrimdışı İzle"),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("dl-refresh-sub-{idx}-{}", item.id)))
                        .h(t.s(36.0))
                        .px(t.s(12.0))
                        .rounded(t.pill_radius())
                        .bg(t.bg_control)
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
                            s.bg(hover_control)
                                .border_color(border_strong)
                                .text_color(text_primary)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.refresh_download_subtitles(&id_refresh_sub, cx);
                        }))
                        .child("Altyazı Yenile / AI Çevir"),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("dl-delete-{idx}-{}", item.id)))
                        .h(t.s(36.0))
                        .px(t.s(11.0))
                        .rounded(t.pill_radius())
                        .bg(t.bg_control)
                        .border_1()
                        .border_color(t.border_hairline)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .text_size(t.s(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text_secondary)
                        .cursor_pointer()
                        .hover(move |s| {
                            s.bg(err_bg)
                                .text_color(err_color)
                                .border_color(err_color.alpha(0.35))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.delete_download(&id_delete, cx);
                        }))
                        .child(icon_trash(t.s(12.0), t.text_muted))
                        .child("Sil"),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{
        format_download_folder_display, format_queue_subtitle_note, format_queue_telemetry_line,
        item_matches_filter, queue_sort_rank, subtitle_pill_spec, SubtitlePillTone,
    };
    use crate::app::DownloadsFilterTab;
    use crate::core::downloads::{
        DownloadItem, DownloadLiveMetrics, DownloadStatus, DownloadSubtitleStatus,
    };

    #[test]
    fn demo_showcase_redacts_download_folder_path_strictly() {
        let raw = "D:\\PrivateMedia\\MyName\\AetherPlayer";
        assert_eq!(
            format_download_folder_display(raw, true),
            "Videolar / AetherPlayer"
        );
        assert_eq!(format_download_folder_display(raw, false), raw);
        assert_eq!(
            format_download_folder_display("   ", false),
            "Videolar / AetherPlayer"
        );
    }

    #[test]
    fn subtitle_pill_tones_match_design_semantics() {
        assert_eq!(
            subtitle_pill_spec(&DownloadSubtitleStatus::ReadyTr {
                source: "OpenSubtitles".into()
            }),
            ("TR Altyazı Hazır", SubtitlePillTone::Emerald)
        );
        assert_eq!(
            subtitle_pill_spec(&DownloadSubtitleStatus::ReadyAiTr {
                engine: "Local AI".into()
            }),
            ("AI TR Altyazı", SubtitlePillTone::Emerald)
        );
        assert_eq!(
            subtitle_pill_spec(&DownloadSubtitleStatus::ReadyEnOnly),
            ("Yalnızca EN", SubtitlePillTone::Amber)
        );
        assert_eq!(
            subtitle_pill_spec(&DownloadSubtitleStatus::Missing),
            ("Altyazı Yok", SubtitlePillTone::Muted)
        );
    }

    #[test]
    fn queue_telemetry_and_filter_partitioning_work_cleanly() {
        let mut movie = DownloadItem::default();
        movie.id = "tt15239678".into();
        movie.media_type = "movie".into();
        movie.status = DownloadStatus::Downloading;
        movie.total_bytes = Some(2 * 1024 * 1024 * 1024);

        let mut series = DownloadItem::default();
        series.id = "tt0903747_s01e01".into();
        series.media_type = "series".into();
        series.season = Some(1);
        series.episode = Some(1);
        series.status = DownloadStatus::Paused;

        assert!(item_matches_filter(&movie, DownloadsFilterTab::All));
        assert!(item_matches_filter(&movie, DownloadsFilterTab::Movies));
        assert!(!item_matches_filter(&movie, DownloadsFilterTab::Series));
        assert!(item_matches_filter(&series, DownloadsFilterTab::Series));
        assert!(!item_matches_filter(&series, DownloadsFilterTab::Movies));

        assert!(queue_sort_rank(&DownloadStatus::Downloading) < queue_sort_rank(&DownloadStatus::Paused));
        assert!(queue_sort_rank(&DownloadStatus::Paused) < queue_sort_rank(&DownloadStatus::Failed("err".into())));

        let metrics = DownloadLiveMetrics::with_initial(1024 * 1024 * 1024, Some(2 * 1024 * 1024 * 1024));
        metrics.set_speed_bps(12 * 1024 * 1024);
        metrics.set_eta_secs(Some(85));
        metrics.set_sub_ai_pct(64);
        let line = format_queue_telemetry_line(&movie, Some(&metrics), 0.5);
        assert!(line.contains("%50"), "line={line}");
        assert!(line.contains("1.00 GB / 2.00 GB"), "line={line}");
        assert!(line.contains("12.0 MB/s"), "line={line}");
        assert!(line.contains("1 dk 25 sn"), "line={line}");
        assert_eq!(
            format_queue_subtitle_note(&movie, Some(&metrics)).as_deref(),
            Some("AI TR Altyazı %64")
        );
    }
}
