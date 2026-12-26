use gpui::{div, prelude::*, px, rgba, AnyElement, Context, FontWeight, MouseButton, SharedString};

use crate::app::{AetherApp, AiSubSource, Route, SubStudioTab};
use crate::core::subtitles::active_skip_segment;
use crate::core::translate::decode_html_entities;
use crate::player::{format_playback_time, SubStylePreset};
use crate::ui::cinema_player::{
    active_subtitle_badge_label, can_export_active_subtitle, format_cinema_timestamp,
    format_sub_delay_inline_label, is_active_subtitle_manual_local, sanitize_cue_preview_line,
    select_visible_subtitle_candidates, SUB_FPS_PRESETS,
};
use crate::ui::theme::ThemeTokens;
use crate::ui::{format_runtime_tr, icon_check, truncate_words};

/// Renders the Live Native `libmpv` Companion Control Bar + expandable 3-Tab Subtitle Studio
/// + X-Ray Info Panel + Skip Intro trigger + Speed/Volume/Shader controls.
/// Harmonized with the Cinema Player's borderless, hairline-divided visual language.
pub fn render_player_companion(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> Option<AnyElement> {
    if matches!(app.route, Route::Player) {
        return None;
    }
    let mpv = &app.mpv_state;
    let is_active = app.has_active_playback_session();
    if !is_active && !app.player_bar_expanded && !app.sub_studio_open && !app.xray_open {
        return None;
    }

    let progress = mpv.progress_ratio() as f32;
    let time_now = format_playback_time(mpv.time_pos);
    let time_total = format_playback_time(mpv.duration);
    let active_skip = if app.config.skip_intro_enabled {
        active_skip_segment(&app.skip_segments, mpv.time_pos).cloned()
    } else {
        None
    };

    let title_label = mpv
        .media_title
        .as_deref()
        .map(decode_html_entities)
        .or_else(|| {
            app.now_playing_meta
                .as_ref()
                .map(|m| decode_html_entities(&m.name))
        })
        .unwrap_or_else(|| "libmpv Oynatıcı Stüdyosu (Hazır)".to_string());

    let mut tech_parts = Vec::new();
    if mpv.width > 0 && mpv.height > 0 {
        tech_parts.push(format!("{}x{}", mpv.width, mpv.height));
    }
    if let Some(ref vc) = mpv.video_codec {
        tech_parts.push(vc.to_uppercase());
    }
    if let Some(ref ac) = mpv.audio_codec {
        tech_parts.push(ac.to_uppercase());
    }
    if mpv.buffering {
        tech_parts.push(format!("Önbellek %{}", mpv.cache_buffering_state));
    } else if mpv.failover.switching {
        tech_parts.push(format!(
            "Sonraki kaynak ({}/{})",
            mpv.failover.current_index + 1,
            mpv.failover.total_candidates.max(1)
        ));
    } else if mpv.failover.active {
        tech_parts.push(format!(
            "Bağlanıyor ({}/{})",
            mpv.failover.current_index + 1,
            mpv.failover.total_candidates.max(1)
        ));
    } else if !is_active {
        tech_parts.push(if app.libmpv_available {
            "libmpv-2.dll Hazır".to_string()
        } else {
            "libmpv bulunamadı".to_string()
        });
    }
    let tech_line = tech_parts.join(" · ");
    let show_connecting_actions = !mpv.first_frame_ready
        && (mpv.failover.active || mpv.failover.switching || mpv.buffering || mpv.error.is_some());

    let hover_bg = t.bg_surface_hover;
    let cta_hover = t.cta_bg_hover;

    Some(
        div()
            .w_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(t.bg_sidebar)
            .border_t_1()
            .border_color(t.border_subtle)
            // Expandable upper companion panels (X-Ray and/or 3-Tab Subtitle Studio)
            .when(app.xray_open, |el| {
                el.child(render_xray_panel(app, t, cx))
            })
            .when(app.sub_studio_open, |el| {
                el.child(render_subtitle_studio(app, t, cx))
            })
            // Sleek hairline timeline bar along top of Companion Control Bar
            .child(
                div()
                    .w_full()
                    .h(px(3.0))
                    .bg(t.bg_surface)
                    .child(div().h_full().w(gpui::relative(progress)).bg(t.accent)),
            )
            // Primary Companion Transport & Controls Row (borderless, calm spacing)
            .child(
                div()
                    .w_full()
                    .px(t.s(20.0))
                    .py(t.s(10.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(t.s(14.0))
                    // Left: Now Playing Title + Live Technical Specs + Skip Intro / Failover
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(t.s(12.0))
                            .flex_1()
                            .min_w_0()
                            .child(
                                div().w(px(7.0)).h(px(7.0)).rounded_full().bg(if mpv.playing {
                                    t.status_ok
                                } else if mpv.buffering {
                                    t.status_warn
                                } else if mpv.error.is_some() {
                                    t.status_err
                                } else {
                                    t.text_muted
                                }),
                            )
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
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.text_primary)
                                            .truncate()
                                            .child(title_label),
                                    )
                                    .child(
                                        div()
                                            .text_size(t.s(11.0))
                                            .text_color(t.text_muted)
                                            .truncate()
                                            .child(format!("{time_now} / {time_total} · {tech_line}")),
                                    ),
                            )
                            .when_some(active_skip, |el, seg| {
                                el.child(
                                    div()
                                        .id("player-skip-intro-btn")
                                        .px(t.s(12.0))
                                        .py(t.s(6.0))
                                        .rounded_full()
                                        .bg(t.cta_bg)
                                        .text_color(t.cta_text)
                                        .text_size(t.s(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(cta_hover))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.trigger_skip_active_segment(cx);
                                        }))
                                        .child(seg.kind.label_tr()),
                                )
                            })
                            .when(show_connecting_actions, |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(t.s(6.0))
                                        .child(
                                            div()
                                                .id("player-connecting-skip-btn")
                                                .px(t.s(10.0))
                                                .py(t.s(5.0))
                                                .rounded_full()
                                                .bg(t.bg_surface)
                                                .text_size(t.s(11.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(t.text_primary)
                                                .cursor_pointer()
                                                .hover(move |s| s.bg(hover_bg))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.skip_to_next_stream_candidate(cx);
                                                }))
                                                .child("Sonraki Kaynağı Dene"),
                                        )
                                        .child(
                                            div()
                                                .id("player-connecting-recovery-btn")
                                                .px(t.s(10.5))
                                                .py(t.s(5.0))
                                                .rounded_full()
                                                .bg(t.cta_bg)
                                                .text_size(t.s(11.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.cta_text)
                                                .cursor_pointer()
                                                .hover(move |s| s.bg(cta_hover))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.enter_player_route(Some(window), cx);
                                                    this.open_player_recovery_overlay(cx);
                                                }))
                                                .child("Kaynak / Bölüm Seç"),
                                        ),
                                )
                            }),
                    )
                    // Center: Clean Transport Controls (-10s, Play/Pause, +10s)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(t.s(4.0))
                            .flex_shrink_0()
                            .child(
                                div()
                                    .id("player-seek-back")
                                    .px(t.s(9.0))
                                    .py(t.s(6.5))
                                    .rounded(px(8.0))
                                    .text_size(t.s(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_secondary)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg).text_color(t.text_primary))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.mpv_seek_rel(-10.0, cx);
                                    }))
                                    .child("-10s"),
                            )
                            .child(
                                div()
                                    .id("player-play-pause")
                                    .px(t.s(15.0))
                                    .py(t.s(6.5))
                                    .rounded_full()
                                    .bg(t.cta_bg)
                                    .text_color(t.cta_text)
                                    .text_size(t.s(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(cta_hover))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.mpv_toggle_pause(cx);
                                    }))
                                    .child(if mpv.paused || !mpv.playing {
                                        "Oynat"
                                    } else {
                                        "Duraklat"
                                    }),
                            )
                            .child(
                                div()
                                    .id("player-seek-fwd")
                                    .px(t.s(9.0))
                                    .py(t.s(6.5))
                                    .rounded(px(8.0))
                                    .text_size(t.s(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_secondary)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg).text_color(t.text_primary))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.mpv_seek_rel(10.0, cx);
                                    }))
                                    .child("+10s"),
                            ),
                    )
                    // Right: Borderless Volume, Speed, Shader, X-Ray, Subtitle Studio, Cinema Mode, Stop
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(t.s(4.0))
                            .flex_shrink_0()
                            // Borderless volume stepper
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(1.0))
                                    .child(
                                        div()
                                            .id("player-vol-down")
                                            .px(px(6.0))
                                            .py(px(4.0))
                                            .rounded(px(6.0))
                                            .text_size(t.s(11.5))
                                            .text_color(t.text_secondary)
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(hover_bg))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.mpv_adjust_volume(-10.0, cx);
                                            }))
                                            .child("-"),
                                    )
                                    .child(
                                        div()
                                            .id("player-vol-mute")
                                            .px(px(6.0))
                                            .py(px(4.0))
                                            .rounded(px(6.0))
                                            .text_size(t.s(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(if mpv.muted {
                                                t.status_err
                                            } else {
                                                t.text_primary
                                            })
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(hover_bg))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.mpv_toggle_mute(cx);
                                            }))
                                            .child(if mpv.muted {
                                                "Sessiz".to_string()
                                            } else {
                                                format!("Ses {:.0}%", mpv.volume)
                                            }),
                                    )
                                    .child(
                                        div()
                                            .id("player-vol-up")
                                            .px(px(6.0))
                                            .py(px(4.0))
                                            .rounded(px(6.0))
                                            .text_size(t.s(11.5))
                                            .text_color(t.text_secondary)
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(hover_bg))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.mpv_adjust_volume(10.0, cx);
                                            }))
                                            .child("+"),
                                    ),
                            )
                            // Speed cycle button
                            .child({
                                let next_speed = match (mpv.speed * 100.0).round() as i32 {
                                    ..=85 => 1.0,
                                    86..=110 => 1.25,
                                    111..=135 => 1.5,
                                    136..=175 => 2.0,
                                    _ => 0.75,
                                };
                                div()
                                    .id("player-speed-cycle")
                                    .px(t.s(8.0))
                                    .py(t.s(6.0))
                                    .rounded(px(8.0))
                                    .text_size(t.s(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_secondary)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg).text_color(t.text_primary))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.mpv_set_speed(next_speed, cx);
                                    }))
                                    .child(format!("{:.2}x", mpv.speed))
                            })
                            // Shader Profile cycle button
                            .child({
                                let next_shader = mpv.shader_profile.next();
                                div()
                                    .id("player-shader-cycle")
                                    .px(t.s(8.5))
                                    .py(t.s(6.0))
                                    .rounded(px(8.0))
                                    .text_size(t.s(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_secondary)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg).text_color(t.text_primary))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.mpv_apply_shader(next_shader, cx);
                                    }))
                                    .child(format!("Shader: {}", mpv.shader_profile.short_label_tr()))
                            })
                            // Sources / Recovery launcher (ALWAYS visible)
                            .child(
                                div()
                                    .id("player-sources-recovery-btn")
                                    .px(t.s(9.0))
                                    .py(t.s(6.0))
                                    .rounded(px(8.0))
                                    .text_size(t.s(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_secondary)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg).text_color(t.text_primary))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.enter_player_route(Some(window), cx);
                                        this.open_player_recovery_overlay(cx);
                                    }))
                                    .child("Kaynaklar"),
                            )
                            // X-Ray Info Panel toggle
                            .child(
                                div()
                                    .id("player-xray-toggle")
                                    .px(t.s(9.0))
                                    .py(t.s(6.0))
                                    .rounded(px(8.0))
                                    .bg(if app.xray_open {
                                        t.bg_surface_hover
                                    } else {
                                        rgba(0x00000000).into()
                                    })
                                    .text_size(t.s(11.0))
                                    .font_weight(if app.xray_open {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(if app.xray_open {
                                        t.text_primary
                                    } else {
                                        t.text_secondary
                                    })
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg).text_color(t.text_primary))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.xray_open = !this.xray_open;
                                        if this.xray_open {
                                            this.sub_studio_open = false;
                                        }
                                        cx.notify();
                                    }))
                                    .child("X-Ray"),
                            )
                            // 3-Tab Subtitle Studio toggle
                            .child(
                                div()
                                    .id("player-sub-studio-toggle")
                                    .px(t.s(9.5))
                                    .py(t.s(6.0))
                                    .rounded(px(8.0))
                                    .bg(if app.sub_studio_open {
                                        t.bg_surface_hover
                                    } else {
                                        rgba(0x00000000).into()
                                    })
                                    .text_size(t.s(11.0))
                                    .font_weight(if app.sub_studio_open {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(if app.sub_studio_open {
                                        t.text_primary
                                    } else {
                                        t.text_secondary
                                    })
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg).text_color(t.text_primary))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.sub_studio_open = !this.sub_studio_open;
                                        if this.sub_studio_open {
                                            this.xray_open = false;
                                        }
                                        cx.notify();
                                    }))
                                    .child("Altyazı Stüdyosu"),
                            )
                            // Full-Window Cinema Mode CTA
                            .child(
                                div()
                                    .id("player-open-cinema-btn")
                                    .ml(t.s(4.0))
                                    .px(t.s(12.0))
                                    .py(t.s(6.0))
                                    .rounded_full()
                                    .bg(t.cta_bg)
                                    .text_color(t.cta_text)
                                    .text_size(t.s(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(cta_hover))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.enter_player_route(Some(window), cx);
                                    }))
                                    .child("Sinema Modu"),
                            )
                            // Stop / Close bar
                            .child(
                                div()
                                    .id("player-stop-btn")
                                    .px(t.s(8.5))
                                    .py(t.s(6.0))
                                    .rounded(px(8.0))
                                    .text_size(t.s(11.0))
                                    .text_color(t.text_muted)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg).text_color(t.text_primary))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.has_active_playback_session() {
                                            this.mpv_stop(cx);
                                        } else {
                                            this.player_bar_expanded = false;
                                            this.sub_studio_open = false;
                                            this.xray_open = false;
                                            cx.notify();
                                        }
                                    }))
                                    .child(if is_active { "Durdur" } else { "Kapat" }),
                            ),
                    ),
            )
            .into_any_element(),
    )
}

/// 3-Tab Subtitle Studio (`Altyazılar` | `Senkron` | `Görünüm`) — borderless hairline layout.
fn render_subtitle_studio(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let active_badge = active_subtitle_badge_label(app);
    let tabs = [
        (SubStudioTab::Subtitles, "Altyazılar"),
        (SubStudioTab::Sync, "Senkron"),
        (SubStudioTab::Appearance, "Görünüm"),
    ];

    div()
        .w_full()
        .bg(t.bg_elevated)
        .border_b_1()
        .border_color(t.border_subtle)
        .flex()
        .flex_col()
        // Header + Active Source Badge + Borderless Underline Tabs
        .child(
            div()
                .px(t.s(22.0))
                .pt(t.s(14.0))
                .border_b_1()
                .border_color(t.border_subtle)
                .flex()
                .flex_row()
                .items_end()
                .justify_between()
                .gap(t.s(14.0))
                .child(
                    div()
                        .pb(t.s(10.0))
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(t.s(10.0))
                        .min_w_0()
                        .child(
                            div()
                                .text_size(t.s(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_primary)
                                .child("Altyazı Stüdyosu"),
                        )
                        .when_some(active_badge, |row, badge| {
                            row.child(
                                div()
                                    .px(t.s(9.0))
                                    .py(px(2.5))
                                    .rounded_full()
                                    .bg(t.bg_surface)
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(5.5))
                                    .max_w(t.s(300.0))
                                    .child(
                                        div()
                                            .w(px(5.5))
                                            .h(px(5.5))
                                            .rounded_full()
                                            .bg(if app.sub_translating {
                                                t.accent
                                            } else {
                                                t.status_ok
                                            })
                                            .flex_shrink_0(),
                                    )
                                    .child(
                                        div()
                                            .text_size(t.s(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.text_primary)
                                            .truncate()
                                            .child(badge),
                                    ),
                            )
                        })
                        .when_some(app.sub_status_msg.as_ref(), |el, msg| {
                            el.child(
                                div()
                                    .text_size(t.s(11.5))
                                    .text_color(t.text_muted)
                                    .truncate()
                                    .child(msg.clone()),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(18.0))
                        .flex_shrink_0()
                        .children(tabs.into_iter().map(|(tab, label)| {
                            let active = app.sub_studio_tab == tab;
                            div()
                                .id(SharedString::from(format!("sub-tab-{label}")))
                                .pb(t.s(10.0))
                                .relative()
                                .text_size(t.s(12.0))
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
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.sub_studio_tab = tab;
                                    cx.notify();
                                }))
                                .child(label)
                                .when(active, |el| {
                                    el.child(
                                        div()
                                            .absolute()
                                            .left_0()
                                            .right_0()
                                            .bottom_0()
                                            .h(px(2.0))
                                            .rounded_full()
                                            .bg(t.text_primary),
                                    )
                                })
                        })),
                ),
        )
        // Tab Content
        .child(match app.sub_studio_tab {
            SubStudioTab::Subtitles => render_sub_tab_subtitles(app, t, cx),
            SubStudioTab::Sync => render_sub_tab_sync(app, t, cx),
            SubStudioTab::Appearance => render_sub_tab_appearance(app, t, cx),
        })
        .into_any_element()
}

fn render_sub_tab_subtitles(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let hover_bg = t.bg_surface_hover;
    let cta_hover = t.cta_bg_hover;
    let sub_tracks = app.mpv_state.subtitle_tracks();
    let visible_candidates = select_visible_subtitle_candidates(&app.sub_candidates);
    let visible_count = visible_candidates.len();
    let total_candidates = app.sub_candidates.len();
    let has_tr_sub = app.has_turkish_subtitle();
    let ai_ready = app.ai_ready_for_auto();
    let engine_badge = app.ai_subtitle_engine_badge();
    let show_error_bar =
        !app.sub_translating && (app.ai_sub_needs_setup || app.ai_sub_error.is_some());
    let sub_delay = app.mpv_state.sub_delay;
    let delay_nonzero = sub_delay.is_finite() && sub_delay.abs() >= 0.005;
    let delay_reset_label = format_sub_delay_inline_label(sub_delay);
    let can_export = can_export_active_subtitle(app);
    let is_manual_local = is_active_subtitle_manual_local(app);
    let manual_is_en = is_manual_local && app.active_sub_lang.as_deref() == Some("en");

    div()
        .flex()
        .flex_col()
        // 1. 1-Click Self-Healing Recovery Strip (ALWAYS visible)
        .child(
            div()
                .px(t.s(22.0))
                .py(t.s(11.0))
                .bg(t.bg_surface)
                .border_b_1()
                .border_color(t.border_subtle)
                .flex()
                .flex_col()
                .gap(t.s(8.0))
                .when(!has_tr_sub && !app.sub_translating, |col| {
                    col.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(t.s(6.0))
                            .child(
                                div()
                                    .w(px(6.0))
                                    .h(px(6.0))
                                    .rounded_full()
                                    .bg(if ai_ready { t.status_ok } else { t.status_warn })
                                    .flex_shrink_0(),
                            )
                            .child(
                                div()
                                    .text_size(t.s(11.5))
                                    .text_color(t.text_secondary)
                                    .truncate()
                                    .child(format!(
                                        "Türkçe altyazı bulunamadı · AI Motoru: {engine_badge}"
                                    )),
                            ),
                    )
                })
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(t.s(10.0))
                        // Left: 3 Instant Recovery Buttons + Clean Çift Dil Toggle
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap(t.s(6.0))
                                .child(
                                    div()
                                        .id("sub-reject-next-btn")
                                        .px(t.s(11.5))
                                        .py(t.s(6.0))
                                        .rounded(px(8.0))
                                        .bg(t.bg_elevated)
                                        .text_size(t.s(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_primary)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.reject_current_and_try_next_turkish(cx);
                                        }))
                                        .child("Bozuk / Uyumsuz? Sonrakini Dene"),
                                )
                                .child(
                                    div()
                                        .id("sub-force-rescan-btn")
                                        .px(t.s(11.5))
                                        .py(t.s(6.0))
                                        .rounded(px(8.0))
                                        .bg(t.bg_elevated)
                                        .text_size(t.s(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_secondary)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg).text_color(t.text_primary))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.force_rescan_subtitles_from_internet(cx);
                                        }))
                                        .child(if app.sub_loading {
                                            "Aranıyor..."
                                        } else {
                                            "İnternetten Yeniden Ara"
                                        }),
                                )
                                .child(
                                    div()
                                        .id("sub-translate-best-en-btn")
                                        .px(t.s(12.0))
                                        .py(t.s(6.0))
                                        .rounded(px(8.0))
                                        .bg(if !has_tr_sub && !app.sub_translating {
                                            t.cta_bg
                                        } else {
                                            t.bg_elevated
                                        })
                                        .text_size(t.s(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(if !has_tr_sub && !app.sub_translating {
                                            t.cta_text
                                        } else {
                                            t.text_primary
                                        })
                                        .cursor_pointer()
                                        .hover(move |s| {
                                            if !has_tr_sub && !app.sub_translating {
                                                s.bg(cta_hover)
                                            } else {
                                                s.bg(hover_bg)
                                            }
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.translate_best_english_with_ai(cx);
                                        }))
                                        .child(if app.sub_translating {
                                            "AI Çevriliyor..."
                                        } else {
                                            "En İyi İngilizceyi AI ile Çevir"
                                        }),
                                )
                                .child(
                                    div()
                                        .id("sub-dual-toggle-btn")
                                        .px(t.s(11.0))
                                        .py(t.s(6.0))
                                        .rounded(px(8.0))
                                        .bg(if app.config.dual_sub {
                                            t.bg_surface_hover
                                        } else {
                                            t.bg_elevated
                                        })
                                        .text_size(t.s(11.5))
                                        .font_weight(if app.config.dual_sub {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        })
                                        .text_color(if app.config.dual_sub {
                                            t.text_primary
                                        } else {
                                            t.text_secondary
                                        })
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg).text_color(t.text_primary))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_dual_subtitle(cx);
                                        }))
                                        .child(if app.config.dual_sub {
                                            "Çift Dil: TR+EN"
                                        } else {
                                            "Çift Dil"
                                        }),
                                )
                                .child(
                                    div()
                                        .id("panel-sub-import-local")
                                        .px(t.s(11.0))
                                        .py(t.s(6.0))
                                        .rounded(px(8.0))
                                        .bg(t.bg_elevated)
                                        .text_size(t.s(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_primary)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.open_manual_subtitle_picker(cx);
                                        }))
                                        .child("Dosyadan Yükle (.srt/.ass)"),
                                )
                                .when(can_export, |row| {
                                    row.child(
                                        div()
                                            .id("panel-sub-export-srt")
                                            .px(t.s(10.5))
                                            .py(t.s(6.0))
                                            .rounded(px(8.0))
                                            .bg(t.bg_elevated)
                                            .text_size(t.s(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.text_secondary)
                                            .cursor_pointer()
                                            .hover(move |s| {
                                                s.bg(hover_bg).text_color(t.text_primary)
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.export_active_subtitle_as_srt(cx);
                                            }))
                                            .child("Dışa Aktar (.srt)"),
                                    )
                                })
                                .when(manual_is_en, |row| {
                                    row.child(
                                        div()
                                            .id("panel-sub-translate-manual-en")
                                            .px(t.s(11.5))
                                            .py(t.s(6.0))
                                            .rounded(px(8.0))
                                            .bg(t.cta_bg)
                                            .text_size(t.s(11.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.cta_text)
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(cta_hover))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.translate_active_manual_subtitle_with_ai(cx);
                                            }))
                                            .child(if app.sub_translating {
                                                "AI Çevriliyor..."
                                            } else {
                                                "Bu Dosyayı AI ile Çevir"
                                            }),
                                    )
                                })
                                .when(is_manual_local, |row| {
                                    row.child(
                                        div()
                                            .id("panel-sub-clear-manual")
                                            .px(t.s(10.5))
                                            .py(t.s(6.0))
                                            .rounded(px(8.0))
                                            .bg(t.status_err_bg)
                                            .text_size(t.s(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.status_err)
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(hover_bg))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.clear_manual_subtitle_pref(cx);
                                            }))
                                            .child("Yerel Altyazıyı Kaldır"),
                                    )
                                }),
                        )
                        // Right: Inline Instant Sync Bar (-0.5s | -0.1s | Sıfırla (0.0s) | +0.1s | +0.5s)
                        .child(
                            div()
                                .id("panel-sub-inline-sync-bar")
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(4.0))
                                .child(
                                    div()
                                        .mr(t.s(4.0))
                                        .text_size(t.s(11.0))
                                        .text_color(t.text_muted)
                                        .child("Senkron"),
                                )
                                .child(
                                    div()
                                        .id("panel-inline-sync-m05")
                                        .px(t.s(8.0))
                                        .py(t.s(4.5))
                                        .rounded(px(6.0))
                                        .bg(t.bg_elevated)
                                        .text_size(t.s(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_primary)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.mpv_adjust_sub_delay(-0.5, cx);
                                        }))
                                        .child("-0.5s"),
                                )
                                .child(
                                    div()
                                        .id("panel-inline-sync-m01")
                                        .px(t.s(8.0))
                                        .py(t.s(4.5))
                                        .rounded(px(6.0))
                                        .bg(t.bg_elevated)
                                        .text_size(t.s(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_primary)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.mpv_adjust_sub_delay(-0.1, cx);
                                        }))
                                        .child("-0.1s"),
                                )
                                .child(
                                    div()
                                        .id("panel-inline-sync-reset")
                                        .px(t.s(9.5))
                                        .py(t.s(4.5))
                                        .rounded(px(6.0))
                                        .bg(if delay_nonzero {
                                            t.bg_surface_hover
                                        } else {
                                            t.bg_elevated
                                        })
                                        .text_size(t.s(11.0))
                                        .font_weight(if delay_nonzero {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        })
                                        .text_color(if delay_nonzero {
                                            t.text_primary
                                        } else {
                                            t.text_secondary
                                        })
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg).text_color(t.text_primary))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.mpv_reset_sub_delay(cx);
                                        }))
                                        .child(delay_reset_label),
                                )
                                .child(
                                    div()
                                        .id("panel-inline-sync-p01")
                                        .px(t.s(8.0))
                                        .py(t.s(4.5))
                                        .rounded(px(6.0))
                                        .bg(t.bg_elevated)
                                        .text_size(t.s(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_primary)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.mpv_adjust_sub_delay(0.1, cx);
                                        }))
                                        .child("+0.1s"),
                                )
                                .child(
                                    div()
                                        .id("panel-inline-sync-p05")
                                        .px(t.s(8.0))
                                        .py(t.s(4.5))
                                        .rounded(px(6.0))
                                        .bg(t.bg_elevated)
                                        .text_size(t.s(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_primary)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.mpv_adjust_sub_delay(0.5, cx);
                                        }))
                                        .child("+0.5s"),
                                ),
                        ),
                ),
        )
        // 2. Flat Live AI Progress Strip while translating
        .when(app.sub_translating, |el| {
            let (pct, done, total, model_lbl) = if let Some(ref p) = app.ai_sub_progress {
                (p.percent, p.translated_cues, p.total_cues, p.model.clone())
            } else {
                (0u8, 0usize, 0usize, app.ai_subtitle_engine_badge())
            };
            let headline = if total > 0 {
                format!("AI Çeviri · %{pct} · {done}/{total} satır")
            } else {
                "AI Çeviri hazırlanıyor...".to_string()
            };
            let fill_ratio = if total > 0 {
                (pct as f32 / 100.0).clamp(0.04, 1.0)
            } else {
                0.08
            };

            el.child(
                div()
                    .id("panel-ai-progress-card")
                    .px(t.s(22.0))
                    .py(t.s(11.0))
                    .bg(t.bg_surface)
                    .border_b_1()
                    .border_color(t.border_subtle)
                    .flex()
                    .flex_col()
                    .gap(t.s(7.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(t.s(10.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(t.s(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_primary)
                                    .child(headline),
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
                                            .text_size(t.s(11.0))
                                            .text_color(t.text_muted)
                                            .child(model_lbl),
                                    )
                                    .child(
                                        div()
                                            .id("panel-ai-cancel-btn")
                                            .px(t.s(10.0))
                                            .py(px(4.0))
                                            .rounded(px(6.0))
                                            .bg(t.bg_elevated)
                                            .text_size(t.s(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.text_primary)
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(hover_bg))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cancel_ai_subtitle_translation(cx);
                                            }))
                                            .child("İptal"),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(3.0))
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
                    )
                    .child(
                        div()
                            .text_size(t.s(10.5))
                            .text_color(t.text_muted)
                            .child("İlk satırlar oynatıcıya anlık yükleniyor"),
                    ),
            )
        })
        // 3. Flat Zero-Config Setup / Error Strip
        .when(show_error_bar, |el| {
            let err_text = app.ai_sub_error.clone().unwrap_or_else(|| {
                "AI motoru yapılandırılmadı. Yerel Ollama başlatın veya Ayarlar'dan API anahtarı ekleyin."
                    .to_string()
            });
            let needs_setup = app.ai_sub_needs_setup;

            el.child(
                div()
                    .id("panel-ai-setup-bar")
                    .px(t.s(22.0))
                    .py(t.s(10.0))
                    .bg(t.bg_surface)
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
                            .text_size(t.s(11.5))
                            .text_color(t.text_primary)
                            .child(err_text),
                    )
                    .when(needs_setup, |row| {
                        row.child(
                            div()
                                .id("panel-ai-open-settings")
                                .flex_shrink_0()
                                .px(t.s(12.0))
                                .py(t.s(6.0))
                                .rounded_full()
                                .bg(t.cta_bg)
                                .text_color(t.cta_text)
                                .text_size(t.s(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .hover(move |s| s.bg(cta_hover))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_ai_settings_from_player(window, cx);
                                }))
                                .child("AI Ayarlarını Aç"),
                        )
                    }),
            )
        })
        // 4. Flat Borderless Candidate (12 TR + 6 EN) & Loaded MPV Track Lists
        .child(
            div()
                .px(t.s(22.0))
                .py(t.s(12.0))
                .flex()
                .flex_row()
                .gap(t.s(18.0))
                // Online Ranked Candidates (up to 12 TR + 6 EN)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(t.s(6.0))
                        .child(
                            div()
                                .px(t.s(8.0))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(t.s(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_muted)
                                        .child(if total_candidates > visible_count {
                                            format!(
                                                "ÇEVRİMİÇİ EŞLEŞMELER ({visible_count} / {total_candidates})"
                                            )
                                        } else {
                                            format!("ÇEVRİMİÇİ EŞLEŞMELER ({visible_count})")
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(t.s(10.0))
                                        .text_color(t.text_muted)
                                        .child("12 TR + 6 EN"),
                                ),
                        )
                        .child(if visible_candidates.is_empty() {
                            div()
                                .px(t.s(8.0))
                                .py(t.s(8.0))
                                .text_size(t.s(11.5))
                                .text_color(t.text_muted)
                                .child(if app.sub_loading {
                                    "Çevrimiçi altyazı kaynakları taranıyor..."
                                } else {
                                    "Altyazı bulmak için 'İnternetten Yeniden Ara'ya basın."
                                })
                                .into_any_element()
                        } else {
                            div()
                                .id("sub-candidates-scroll")
                                .max_h(t.s(210.0))
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .children(visible_candidates.into_iter().map(|(idx, cand)| {
                                    let active = app.sub_active_index == Some(idx)
                                        || app.sub_active_online_url.as_deref()
                                            == Some(cand.url.as_str());
                                    let is_rejected = app.sub_blacklisted_urls.contains(&cand.url);
                                    let is_en = cand.lang_code.eq_ignore_ascii_case("en")
                                        || cand.lang_code.eq_ignore_ascii_case("eng");
                                    let cand_for_ai = cand.clone();
                                    let label = cand
                                        .movie_release_name
                                        .clone()
                                        .or_else(|| cand.subtitle_file_name.clone())
                                        .unwrap_or_else(|| cand.label.clone());
                                    let fps_badge = cand.fps_label();
                                    let is_hi = cand.hearing_impaired || cand.is_sdh;
                                    let is_forced = cand.is_forced;
                                    let source_name = if cand.source.trim().is_empty() {
                                        "Eklenti".to_string()
                                    } else {
                                        cand.source.trim().to_string()
                                    };

                                    div()
                                        .id(SharedString::from(format!("sub-cand-{idx}")))
                                        .px(t.s(10.0))
                                        .py(t.s(6.5))
                                        .rounded(px(8.0))
                                        .bg(if active {
                                            t.bg_surface_hover
                                        } else {
                                            rgba(0x00000000).into()
                                        })
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(t.s(8.0))
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.load_subtitle_candidate(idx, cx);
                                        }))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_col()
                                                .gap(px(2.5))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(t.s(6.0))
                                                        .min_w_0()
                                                        .child(
                                                            div()
                                                                .flex_shrink_0()
                                                                .px(px(5.0))
                                                                .py(px(1.0))
                                                                .rounded(px(4.0))
                                                                .bg(t.bg_surface)
                                                                .text_size(t.s(9.5))
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(if is_rejected {
                                                                    t.text_muted
                                                                } else {
                                                                    t.text_primary
                                                                })
                                                                .child(cand.lang_code.to_uppercase()),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .truncate()
                                                                .text_size(t.s(11.5))
                                                                .font_weight(if active {
                                                                    FontWeight::SEMIBOLD
                                                                } else {
                                                                    FontWeight::NORMAL
                                                                })
                                                                .text_color(if is_rejected {
                                                                    t.text_muted
                                                                } else {
                                                                    t.text_primary
                                                                })
                                                                .child(label),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .flex_row()
                                                        .flex_wrap()
                                                        .items_center()
                                                        .gap(t.s(5.0))
                                                        .child(
                                                            div()
                                                                .text_size(t.s(10.0))
                                                                .text_color(t.text_muted)
                                                                .child(source_name),
                                                        )
                                                        .when_some(fps_badge, |meta_row, fps| {
                                                            meta_row.child(
                                                                div()
                                                                    .px(px(5.0))
                                                                    .py(px(1.0))
                                                                    .rounded(px(4.0))
                                                                    .bg(t.bg_surface)
                                                                    .text_size(t.s(9.5))
                                                                    .text_color(t.text_secondary)
                                                                    .child(fps),
                                                            )
                                                        })
                                                        .when(is_hi, |meta_row| {
                                                            meta_row.child(
                                                                div()
                                                                    .px(px(5.0))
                                                                    .py(px(1.0))
                                                                    .rounded(px(4.0))
                                                                    .bg(t.bg_surface)
                                                                    .text_size(t.s(9.5))
                                                                    .text_color(t.text_muted)
                                                                    .child("HI"),
                                                            )
                                                        })
                                                        .when(is_forced, |meta_row| {
                                                            meta_row.child(
                                                                div()
                                                                    .px(px(5.0))
                                                                    .py(px(1.0))
                                                                    .rounded(px(4.0))
                                                                    .bg(t.bg_surface)
                                                                    .text_size(t.s(9.5))
                                                                    .text_color(t.text_muted)
                                                                    .child("Forced"),
                                                            )
                                                        })
                                                        .when(is_rejected, |meta_row| {
                                                            meta_row.child(
                                                                div()
                                                                    .px(px(5.5))
                                                                    .py(px(1.0))
                                                                    .rounded(px(4.0))
                                                                    .bg(t.bg_surface)
                                                                    .text_size(t.s(9.5))
                                                                    .text_color(t.text_muted)
                                                                    .child("Reddedildi"),
                                                            )
                                                        }),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(t.s(7.0))
                                                .when(is_en, |row| {
                                                    row.child(
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "sub-cand-ai-{idx}"
                                                            )))
                                                            .px(t.s(8.0))
                                                            .py(px(2.5))
                                                            .rounded_full()
                                                            .bg(t.bg_surface)
                                                            .text_size(t.s(10.0))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(t.text_primary)
                                                            .cursor_pointer()
                                                            .hover(move |s| {
                                                                s.bg(t.cta_bg)
                                                                    .text_color(t.cta_text)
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
                                                                    this.start_ai_translate_source(
                                                                        AiSubSource::Online {
                                                                            index: idx,
                                                                            candidate: cand_for_ai
                                                                                .clone(),
                                                                        },
                                                                        false,
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child("AI -> TR"),
                                                    )
                                                })
                                                .child(
                                                    div()
                                                        .text_size(t.s(11.0))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(if is_rejected {
                                                            t.text_muted
                                                        } else if cand.match_score >= 85 {
                                                            t.status_ok
                                                        } else {
                                                            t.text_muted
                                                        })
                                                        .child(format!("{}%", cand.match_score)),
                                                )
                                                .when(active, |row| {
                                                    row.child(icon_check(
                                                        t.s(13.0),
                                                        t.text_primary,
                                                    ))
                                                }),
                                        )
                                }))
                                .into_any_element()
                        }),
                )
                // Active libmpv subtitle tracks (hairline left separator, borderless rows)
                .child(
                    div()
                        .w(t.s(296.0))
                        .pl(t.s(16.0))
                        .border_l_1()
                        .border_color(t.border_subtle)
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .gap(t.s(6.0))
                        .child(
                            div()
                                .px(t.s(8.0))
                                .text_size(t.s(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_muted)
                                .child(format!("MPV PARÇALARI ({})", sub_tracks.len())),
                        )
                        .child(
                            div()
                                .id("panel-mpv-sub-tracks-scroll")
                                .max_h(t.s(210.0))
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child({
                                    let is_off = app.mpv_state.active_sid.is_none();
                                    div()
                                        .id("mpv-sub-off")
                                        .px(t.s(10.0))
                                        .py(t.s(6.0))
                                        .rounded(px(8.0))
                                        .bg(if is_off {
                                            t.bg_surface_hover
                                        } else {
                                            rgba(0x00000000).into()
                                        })
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .text_size(t.s(11.5))
                                        .text_color(t.text_secondary)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.sub_active_index = None;
                                            this.sub_active_online_url = None;
                                            this.sub_active_source_label = None;
                                            this.mpv_select_sub_track(None, cx);
                                        }))
                                        .child("Altyazı Kapalı")
                                        .when(is_off, |row| {
                                            row.child(icon_check(t.s(13.0), t.text_primary))
                                        })
                                })
                                .children(sub_tracks.into_iter().take(10).map(|tr| {
                                    let sid = tr.id;
                                    let selected = app.mpv_state.active_sid == Some(sid);
                                    let is_rejected = app.sub_blacklisted_sids.contains(&sid);
                                    let is_forced = tr.forced;
                                    let is_embedded = !tr.external;
                                    let embedded_ai = app.embedded_english_sub_source(tr);
                                    let tr_label = tr
                                        .title
                                        .clone()
                                        .or_else(|| tr.lang.clone())
                                        .unwrap_or_else(|| format!("Parça #{sid}"));
                                    div()
                                        .id(SharedString::from(format!("mpv-sub-track-{sid}")))
                                        .px(t.s(10.0))
                                        .py(t.s(6.0))
                                        .rounded(px(8.0))
                                        .bg(if selected {
                                            t.bg_surface_hover
                                        } else {
                                            rgba(0x00000000).into()
                                        })
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(t.s(6.0))
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.mpv_select_sub_track(Some(sid), cx);
                                        }))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(t.s(5.0))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_size(t.s(11.5))
                                                        .font_weight(if selected {
                                                            FontWeight::SEMIBOLD
                                                        } else {
                                                            FontWeight::NORMAL
                                                        })
                                                        .text_color(if is_rejected {
                                                            t.text_muted
                                                        } else {
                                                            t.text_primary
                                                        })
                                                        .child(tr_label),
                                                )
                                                .when(is_embedded, |row| {
                                                    row.child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .px(px(4.5))
                                                            .py(px(1.0))
                                                            .rounded(px(4.0))
                                                            .bg(t.bg_surface)
                                                            .text_size(t.s(9.0))
                                                            .text_color(t.text_muted)
                                                            .child("MKV"),
                                                    )
                                                })
                                                .when(is_forced, |row| {
                                                    row.child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .px(px(4.5))
                                                            .py(px(1.0))
                                                            .rounded(px(4.0))
                                                            .bg(t.bg_surface)
                                                            .text_size(t.s(9.0))
                                                            .text_color(t.text_muted)
                                                            .child("Forced"),
                                                    )
                                                })
                                                .when(is_rejected, |row| {
                                                    row.child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .px(px(5.0))
                                                            .py(px(1.0))
                                                            .rounded(px(4.0))
                                                            .bg(t.bg_surface)
                                                            .text_size(t.s(9.0))
                                                            .text_color(t.text_muted)
                                                            .child("Reddedildi"),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(t.s(6.0))
                                                .when_some(embedded_ai, |row, ai_src| {
                                                    row.child(
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "mpv-sub-track-ai-{sid}"
                                                            )))
                                                            .px(t.s(7.5))
                                                            .py(px(2.0))
                                                            .rounded_full()
                                                            .bg(t.bg_surface)
                                                            .text_size(t.s(10.0))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(t.text_primary)
                                                            .cursor_pointer()
                                                            .hover(move |s| {
                                                                s.bg(t.cta_bg)
                                                                    .text_color(t.cta_text)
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
                                                                    this.start_ai_translate_source(
                                                                        ai_src.clone(),
                                                                        false,
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child("AI -> TR"),
                                                    )
                                                })
                                                .when(selected, |row| {
                                                    row.child(icon_check(
                                                        t.s(13.0),
                                                        t.text_primary,
                                                    ))
                                                }),
                                        )
                                })),
                        ),
                ),
        )
        .into_any_element()
}

fn render_sub_tab_sync(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let sub_delay = app.mpv_state.sub_delay;
    let steps: [(&str, f64); 6] = [
        ("-2.0s", -2.0),
        ("-0.5s", -0.5),
        ("-0.1s", -0.1),
        ("+0.1s", 0.1),
        ("+0.5s", 0.5),
        ("+2.0s", 2.0),
    ];
    let hover_bg = t.bg_surface_hover;
    let cta_hover = t.cta_bg_hover;
    let nearby_cues = app.nearby_active_sub_cues();
    let point_a = app.sub_sync_point_a;
    let fps_hint = app.sub_fps_mismatch_hint;
    let duration_warn = app.sub_duration_warning.clone();
    let anchor_busy = app.sub_anchor_sync_busy;
    let anchor_result = app.sub_anchor_sync_result.clone();

    div()
        .id("panel-sub-sync-scroll")
        .max_h(t.s(300.0))
        .overflow_y_scroll()
        .px(t.s(22.0))
        .py(t.s(14.0))
        .flex()
        .flex_col()
        .gap(t.s(12.0))
        // 1. Auto-Alert Banners (FPS mismatch + duration warning)
        .when_some(fps_hint, |col, (from_fps, to_fps)| {
            col.child(
                div()
                    .id("panel-sub-fps-alert-banner")
                    .px(t.s(12.0))
                    .py(t.s(8.5))
                    .rounded(px(9.0))
                    .bg(t.status_warn_bg)
                    .border_1()
                    .border_color(t.status_warn)
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(t.s(10.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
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
                                    .bg(t.status_warn),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(t.s(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_primary)
                                    .child("FPS hız farkı tespit edildi"),
                            ),
                    )
                    .child(
                        div()
                            .id("panel-sub-fps-hint-apply")
                            .flex_shrink_0()
                            .px(t.s(11.0))
                            .py(px(4.5))
                            .rounded(px(7.0))
                            .bg(t.status_warn)
                            .text_size(t.s(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.cta_text)
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.apply_sub_fps_convert(from_fps, to_fps, cx);
                            }))
                            .child(format!("{from_fps:.3} -> {to_fps:.3} Düzelt")),
                    ),
            )
        })
        .when_some(duration_warn, |col, warn| {
            col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(t.s(6.5))
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(px(5.0))
                            .h(px(5.0))
                            .rounded_full()
                            .bg(t.status_warn),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(t.s(11.0))
                            .text_color(t.text_muted)
                            .child(warn),
                    ),
            )
        })
        // 2. Delay Offset Row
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
                                .text_size(t.s(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_primary)
                                .child(format!("Zamanlama Gecikmesi: {:+.2} sn", sub_delay)),
                        )
                        .child(
                            div()
                                .text_size(t.s(11.0))
                                .text_color(t.text_muted)
                                .child(
                                    "Altyazı geç geliyorsa eksi (-), erken geliyorsa artı (+) uygulayın.",
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(t.s(6.0))
                        .children(steps.into_iter().map(|(lbl, delta)| {
                            div()
                                .id(SharedString::from(format!("sub-sync-{lbl}")))
                                .px(t.s(10.5))
                                .py(t.s(6.0))
                                .rounded(px(8.0))
                                .bg(t.bg_surface)
                                .text_size(t.s(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_primary)
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.mpv_adjust_sub_delay(delta, cx);
                                }))
                                .child(lbl)
                        }))
                        .child(
                            div()
                                .id("sub-sync-reset")
                                .px(t.s(12.0))
                                .py(t.s(6.0))
                                .rounded_full()
                                .bg(t.cta_bg)
                                .text_color(t.cta_text)
                                .text_size(t.s(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .hover(move |s| s.bg(cta_hover))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mpv_reset_sub_delay(cx);
                                }))
                                .child("0.0s Sıfırla"),
                        ),
                ),
        )
        // 3. FPS Drift Converter + Embedded Anchor Auto-Sync Row
        .child(
            div()
                .pt(t.s(10.0))
                .border_t_1()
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
                        .flex_wrap()
                        .items_center()
                        .gap(t.s(6.0))
                        .child(
                            div()
                                .mr(t.s(4.0))
                                .text_size(t.s(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_muted)
                                .child("FPS"),
                        )
                        .children(SUB_FPS_PRESETS.iter().enumerate().map(
                            |(idx, &(label, from_fps, to_fps))| {
                                div()
                                    .id(SharedString::from(format!("panel-fps-preset-{idx}")))
                                    .px(t.s(9.5))
                                    .py(t.s(5.5))
                                    .rounded(px(8.0))
                                    .bg(t.bg_surface)
                                    .text_size(t.s(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_primary)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.apply_sub_fps_convert(from_fps, to_fps, cx);
                                    }))
                                    .child(label)
                            },
                        ))
                        .child(
                            div()
                                .id("panel-sub-sync-reset-all")
                                .px(t.s(10.5))
                                .py(t.s(5.5))
                                .rounded(px(8.0))
                                .bg(t.bg_surface_hover)
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_primary)
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.reset_sub_sync_all(cx);
                                }))
                                .child("Sıfırla"),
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
                                .id("panel-sub-anchor-auto-sync")
                                .px(t.s(11.5))
                                .py(t.s(6.0))
                                .rounded(px(8.0))
                                .bg(t.bg_surface)
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if anchor_busy {
                                    t.text_muted
                                } else {
                                    t.text_primary
                                })
                                .when(!anchor_busy, |btn| {
                                    btn.cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.run_embedded_anchor_auto_sync(cx);
                                        }))
                                })
                                .child(if anchor_busy {
                                    "Gömülü parça analiz ediliyor..."
                                } else {
                                    "Gömülü EN ile Otomatik Senkronla"
                                }),
                        )
                        .when_some(anchor_result, |row, res| {
                            let mut summary = format!(
                                "Güven %{} · {:+.2}s",
                                res.confidence_pct, res.offset_b
                            );
                            if let Some(ref note) = res.suggested_fps_note {
                                let trimmed = note.trim();
                                if !trimmed.is_empty() {
                                    summary.push_str(&format!(" · {trimmed}"));
                                }
                            }
                            row.child(
                                div()
                                    .px(t.s(10.0))
                                    .py(t.s(4.5))
                                    .rounded(px(8.0))
                                    .bg(t.bg_surface)
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(t.s(8.0))
                                    .child(
                                        div()
                                            .text_size(t.s(11.0))
                                            .text_color(t.text_primary)
                                            .child(summary),
                                    )
                                    .child(
                                        div()
                                            .id("panel-sub-anchor-apply")
                                            .px(t.s(10.0))
                                            .py(px(3.5))
                                            .rounded_full()
                                            .bg(t.cta_bg)
                                            .text_size(t.s(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.cta_text)
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(cta_hover))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.apply_anchor_sync_result(cx);
                                            }))
                                            .child("Uygula"),
                                    ),
                            )
                        }),
                ),
        )
        // 4. Interactive "Bu Replik Şimdi Söylendi" Cue Scrubber + 2-Point Affine Calibrator
        .child(
            div()
                .pt(t.s(10.0))
                .border_t_1()
                .border_color(t.border_subtle)
                .flex()
                .flex_col()
                .gap(t.s(6.0))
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
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_muted)
                                .child("BU REPLİK ŞİMDİ SÖYLENDİ"),
                        )
                        .child(
                            div()
                                .text_size(t.s(10.5))
                                .text_color(t.text_muted)
                                .child("Satıra tıkla = anında hizala"),
                        ),
                )
                .when_some(point_a, |col, (t_sub1, _t_vid1)| {
                    let ts_a = format_cinema_timestamp(t_sub1, t_sub1 >= 3600.0);
                    col.child(
                        div()
                            .id("panel-sub-point-a-banner")
                            .px(t.s(10.5))
                            .py(t.s(6.5))
                            .rounded(px(8.0))
                            .bg(t.bg_surface)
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
                                    .text_color(t.text_primary)
                                    .child(format!(
                                        "Nokta A kilitli — 60 sn+ ileriden Nokta B seç ([{ts_a}])"
                                    )),
                            )
                            .child(
                                div()
                                    .id("panel-sub-point-cancel")
                                    .flex_shrink_0()
                                    .px(t.s(9.0))
                                    .py(px(3.5))
                                    .rounded(px(6.0))
                                    .bg(t.bg_elevated)
                                    .text_size(t.s(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_primary)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.clear_sub_sync_points(cx);
                                    }))
                                    .child("İptal"),
                            ),
                    )
                })
                .when(nearby_cues.is_empty(), |col| {
                    col.child(
                        div()
                            .text_size(t.s(11.0))
                            .text_color(t.text_muted)
                            .child(
                                "Yakın replik bulunamadı — önce çevrimiçi, AI veya yerel bir altyazı yükleyin.",
                            ),
                    )
                })
                .children(nearby_cues.into_iter().take(5).map(|(cue_idx, cue)| {
                    let cue_start = cue.start_sec;
                    let ts = format_cinema_timestamp(cue_start, cue_start >= 3600.0);
                    let preview = sanitize_cue_preview_line(&cue.text);
                    let has_a = point_a.is_some();

                    div()
                        .id(SharedString::from(format!("panel-sync-cue-{cue_idx}")))
                        .px(t.s(10.0))
                        .py(t.s(6.0))
                        .rounded(px(8.0))
                        .bg(t.bg_surface)
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(t.s(8.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.snap_sub_to_cue_now(cue_start, cx);
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(t.s(7.0))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(t.s(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_muted)
                                        .child(format!("[{ts}]")),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(t.s(11.5))
                                        .text_color(t.text_primary)
                                        .child(preview),
                                ),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("panel-sync-cue-pt-{cue_idx}")))
                                .flex_shrink_0()
                                .px(t.s(8.5))
                                .py(px(3.0))
                                .rounded(px(6.0))
                                .bg(if has_a { t.cta_bg } else { t.bg_elevated })
                                .text_size(t.s(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if has_a { t.cta_text } else { t.text_primary })
                                .cursor_pointer()
                                .hover(move |s| {
                                    if has_a {
                                        s.bg(cta_hover)
                                    } else {
                                        s.bg(hover_bg)
                                    }
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|_, _, _, cx| {
                                        cx.stop_propagation();
                                    }),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if has_a {
                                        this.apply_sub_sync_point_b(cue_start, cx);
                                    } else {
                                        this.mark_sub_sync_point_a(cue_start, cx);
                                    }
                                }))
                                .child(if has_a {
                                    "Nokta B Uygula"
                                } else {
                                    "Nokta A"
                                }),
                        )
                })),
        )
        .into_any_element()
}

fn render_sub_tab_appearance(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let mpv = &app.mpv_state;
    let hover_bg = t.bg_surface_hover;

    div()
        .px(t.s(22.0))
        .py(t.s(14.0))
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
                .gap(t.s(6.0))
                .child(
                    div()
                        .text_size(t.s(11.5))
                        .text_color(t.text_muted)
                        .pr(t.s(4.0))
                        .child("Stil:"),
                )
                .children(SubStylePreset::all().iter().map(|&preset| {
                    let active = mpv.sub_style == preset;
                    div()
                        .id(SharedString::from(format!("sub-style-{}", preset.label_en())))
                        .px(t.s(11.5))
                        .py(t.s(6.0))
                        .rounded(px(8.0))
                        .bg(if active { t.cta_bg } else { t.bg_surface })
                        .text_size(t.s(11.5))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if active { t.cta_text } else { t.text_primary })
                        .cursor_pointer()
                        .hover(move |s| {
                            if active {
                                s.bg(t.cta_bg_hover)
                            } else {
                                s.bg(hover_bg)
                            }
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.mpv_apply_sub_style(preset, cx);
                        }))
                        .child(preset.label_tr())
                })),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(12.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(5.0))
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .text_color(t.text_muted)
                                .child(format!("Boyut {:.1}x", app.config.sub_scale)),
                        )
                        .child(
                            div()
                                .id("sub-scale-down")
                                .px(t.s(9.0))
                                .py(t.s(5.0))
                                .rounded(px(7.0))
                                .bg(t.bg_surface)
                                .text_size(t.s(11.5))
                                .text_color(t.text_primary)
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mpv_adjust_sub_scale(-0.1, cx);
                                }))
                                .child("-"),
                        )
                        .child(
                            div()
                                .id("sub-scale-up")
                                .px(t.s(9.0))
                                .py(t.s(5.0))
                                .rounded(px(7.0))
                                .bg(t.bg_surface)
                                .text_size(t.s(11.5))
                                .text_color(t.text_primary)
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mpv_adjust_sub_scale(0.1, cx);
                                }))
                                .child("+"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(5.0))
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .text_color(t.text_muted)
                                .child(format!("Konum {}%", app.config.sub_pos)),
                        )
                        .child(
                            div()
                                .id("sub-pos-up")
                                .px(t.s(9.0))
                                .py(t.s(5.0))
                                .rounded(px(7.0))
                                .bg(t.bg_surface)
                                .text_size(t.s(11.5))
                                .text_color(t.text_primary)
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mpv_adjust_sub_pos(-2, cx);
                                }))
                                .child("Yukarı"),
                        )
                        .child(
                            div()
                                .id("sub-pos-down")
                                .px(t.s(9.0))
                                .py(t.s(5.0))
                                .rounded(px(7.0))
                                .bg(t.bg_surface)
                                .text_size(t.s(11.5))
                                .text_color(t.text_primary)
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mpv_adjust_sub_pos(2, cx);
                                }))
                                .child("Aşağı"),
                        ),
                ),
        )
        .into_any_element()
}

/// Companion X-Ray Info Panel (borderless cast chips + hairline-separated live telemetry).
fn render_xray_panel(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let meta = app
        .now_playing_meta
        .as_ref()
        .or(app.detail_meta.as_ref())
        .or(app.home_bundle.hero.as_ref());
    let mpv = &app.mpv_state;
    let hover_bg = t.bg_surface_hover;

    let mut facts: Vec<String> = Vec::new();
    if let Some(m) = meta {
        if let Some(y) = m.year.as_ref().or(m.release_info.as_ref()) {
            if !y.trim().is_empty() {
                facts.push(y.trim().to_string());
            }
        }
        if let Some(rt) = m.runtime.as_ref() {
            let formatted = format_runtime_tr(rt);
            if !formatted.is_empty() {
                facts.push(formatted);
            }
        }
        if let Some(imdb) = m.imdb_rating.as_ref() {
            if !imdb.trim().is_empty() {
                facts.push(format!("IMDb {}", imdb.trim()));
            }
        }
    }
    let facts_line = facts.join(" · ");

    div()
        .w_full()
        .px(t.s(22.0))
        .py(t.s(16.0))
        .bg(t.bg_elevated)
        .border_b_1()
        .border_color(t.border_subtle)
        .flex()
        .flex_col()
        .gap(t.s(12.0))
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
                        .flex_wrap()
                        .items_center()
                        .gap(t.s(10.0))
                        .child(
                            div()
                                .text_size(t.s(11.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(t.text_muted)
                                .child("X-RAY"),
                        )
                        .child(
                            div()
                                .text_size(t.s(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_primary)
                                .child(
                                    meta.map(|m| decode_html_entities(&m.name))
                                        .unwrap_or_else(|| "Aktif Oynatma Bilgisi".to_string()),
                                ),
                        )
                        .when(!facts_line.is_empty(), |row| {
                            row.child(
                                div()
                                    .text_size(t.s(11.5))
                                    .text_color(t.text_muted)
                                    .child(facts_line),
                            )
                        }),
                )
                .child(
                    div()
                        .id("xray-close-btn")
                        .px(t.s(10.0))
                        .py(t.s(4.0))
                        .rounded(px(8.0))
                        .text_size(t.s(11.0))
                        .text_color(t.text_secondary)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg).text_color(t.text_primary))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.xray_open = false;
                            cx.notify();
                        }))
                        .child("Kapat"),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .gap(t.s(20.0))
                // Left: Episode / Title overview + borderless Cast chips
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(t.s(10.0))
                        .when_some(
                            app.now_playing_episode
                                .as_ref()
                                .and_then(|e| e.overview.as_ref())
                                .or_else(|| meta.and_then(|m| m.description.as_ref())),
                            |el, overview| {
                                let cleaned = decode_html_entities(&app.display_text_tr(overview));
                                el.child(
                                    div()
                                        .text_size(t.s(12.0))
                                        .line_height(t.s(18.0))
                                        .text_color(t.text_secondary)
                                        .child(truncate_words(&cleaned, 180)),
                                )
                            },
                        )
                        .when_some(meta, |el, m| {
                            el.child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .gap(t.s(6.0))
                                    .children(m.cast.iter().take(6).map(|member| {
                                        div()
                                            .px(t.s(9.0))
                                            .py(t.s(4.5))
                                            .rounded_full()
                                            .bg(t.bg_surface)
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(t.s(6.0))
                                            .child(
                                                div()
                                                    .w(t.s(18.0))
                                                    .h(t.s(18.0))
                                                    .rounded_full()
                                                    .bg(t.bg_base)
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_size(t.s(8.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.text_secondary)
                                                    .child(member.initials.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_size(t.s(11.5))
                                                    .text_color(t.text_primary)
                                                    .child(decode_html_entities(&member.name)),
                                            )
                                    })),
                            )
                        }),
                )
                // Right: Hairline-separated Live Technical Specs (ZERO nested card box)
                .child(
                    div()
                        .w(t.s(280.0))
                        .pl(t.s(18.0))
                        .border_l_1()
                        .border_color(t.border_subtle)
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .gap(t.s(5.0))
                        .child(
                            div()
                                .text_size(t.s(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_muted)
                                .child("TEKNİK YAYIN BİLGİSİ"),
                        )
                        .child(
                            div()
                                .text_size(t.s(12.0))
                                .text_color(t.text_primary)
                                .child(format!(
                                    "Çözünürlük: {}",
                                    if mpv.width > 0 {
                                        format!("{}x{}", mpv.width, mpv.height)
                                    } else {
                                        "Hazır".to_string()
                                    }
                                )),
                        )
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .text_color(t.text_secondary)
                                .child(format!(
                                    "Video: {} · Ses: {}",
                                    mpv.video_codec.as_deref().unwrap_or("—"),
                                    mpv.audio_codec.as_deref().unwrap_or("—")
                                )),
                        )
                        .child(
                            div()
                                .text_size(t.s(11.5))
                                .text_color(t.text_secondary)
                                .child(format!(
                                    "Shader: {} · Hız: {:.2}x",
                                    mpv.shader_profile.label_tr(),
                                    mpv.speed
                                )),
                        )
                        .child(
                            div()
                                .text_size(t.s(11.0))
                                .text_color(t.text_muted)
                                .child(format!(
                                    "FPS: {:.1} · VO: {} · {}",
                                    if mpv.render_fps > 0.5 {
                                        mpv.render_fps
                                    } else {
                                        mpv.video_fps
                                    },
                                    if mpv.vo_backend.is_empty() {
                                        "gpu-next"
                                    } else {
                                        &mpv.vo_backend
                                    },
                                    if mpv.hwdec_active.is_empty() {
                                        "d3d11va"
                                    } else {
                                        &mpv.hwdec_active
                                    }
                                )),
                        ),
                ),
        )
        .into_any_element()
}
