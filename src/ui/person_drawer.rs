use gpui::{
    div, img, prelude::*, px, rgba, AnyElement, Context, FontWeight, MouseButton, ObjectFit,
    Pixels, ScrollEvent, SharedString,
};

use crate::api::person::{PersonCredit, PersonProfile};
use crate::app::{AetherApp, PersonCreditsFilter};
use crate::core::translate::decode_html_entities;
use crate::ui::theme::ThemeTokens;
use crate::ui::{icon_close, render_text_tab, sanitize_synopsis_source};

fn query_initials(name: &str) -> String {
    let parts: Vec<&str> = name.split_whitespace().collect();
    match parts.as_slice() {
        [] => "?".to_string(),
        [single] => single.chars().take(2).collect::<String>().to_uppercase(),
        [first, .., last] => {
            let mut out = String::new();
            if let Some(c) = first.chars().find(|c| c.is_alphanumeric()) {
                out.push(c);
            }
            if let Some(c) = last.chars().find(|c| c.is_alphanumeric()) {
                out.push(c);
            }
            if out.is_empty() {
                "?".to_string()
            } else {
                out.to_uppercase()
            }
        }
    }
}

fn format_credit_facts_line(credit: &PersonCredit) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(ref rel) = credit.release_info {
        let trimmed = rel.trim();
        if !trimmed.is_empty() {
            parts.push(trimmed.to_string());
        }
    }
    if let Some(ref rating) = credit.imdb_rating {
        let trimmed = rating.trim();
        if !trimmed.is_empty() {
            parts.push(format!("IMDb {trimmed}"));
        }
    }
    if parts.is_empty() {
        if credit.media_type.eq_ignore_ascii_case("series") {
            "Dizi".to_string()
        } else {
            "Film".to_string()
        }
    } else {
        parts.join(" · ")
    }
}

fn format_credit_role_subline(credit: &PersonCredit) -> Option<String> {
    let role = credit.role_tr.trim();
    let character = credit
        .character
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    match (character, role.is_empty()) {
        (Some(ch), false) => Some(format!("{ch} · {role}")),
        (Some(ch), true) => Some(ch.to_string()),
        (None, false) => {
            if credit.media_type.eq_ignore_ascii_case("series") {
                if let Some(eps) = credit.episode_count.filter(|&n| n > 0) {
                    return Some(format!("{role} · {eps} bölüm"));
                }
            }
            Some(role.to_string())
        }
        (None, true) => None,
    }
}

/// Renders the Apple TV+ x IMDb Right-Anchored Slide-Over Person Filmography Sheet.
/// Mounted globally above both browse routes and `Route::Player` without pausing playback
/// or losing scroll position.
pub fn render_person_drawer(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> Option<AnyElement> {
    if !app.person_drawer_open {
        return None;
    }

    let profile = app.person_drawer_profile.as_ref();
    let poster_h = t.s(216.0);

    Some(
        div()
            .id("person-drawer-backdrop")
            .absolute()
            .inset_0()
            .bg(rgba(0x0000007a))
            .occlude()
            .flex()
            .flex_row()
            .justify_end()
            .items_stretch()
            .p(t.s(12.0))
            .on_click(cx.listener(|this, _, _, cx| {
                this.close_person_drawer(cx);
            }))
            // Single outer frosted glass sheet (ZERO nested card boxes!)
            .child(
                div()
                    .id("person-drawer-sheet")
                    .w(t.s(512.0))
                    .max_w(gpui::relative(0.92))
                    .h_full()
                    .rounded(px(16.0))
                    .bg(t.bg_sheet)
                    .border_1()
                    .border_color(t.border_strong)
                    .shadow(t.modal_shadow())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| {
                            cx.stop_propagation();
                        }),
                    )
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }))
                    .on_scroll(cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }))
                    // 1. Pinned Identity Header (72x72 circular portrait, Name, TR Professions, Birth Year, X)
                    .child(render_person_header(app, profile, t, cx))
                    // 2. Smooth 120fps Scrollable Body (Bio + Filter Tabs + 3-Col Filmography Grid)
                    .child(
                        div()
                            .id("person-drawer-scroll")
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .overflow_hidden()
                            .track_scroll(app.person_drawer_scroll.handle())
                            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                                if this.person_drawer_scroll.on_vertical_wheel(ev) {
                                    this.note_scroll_activity();
                                    cx.notify();
                                }
                                cx.stop_propagation();
                            }))
                            .child(if app.person_drawer_loading && profile.is_none() {
                                render_person_loading_skeleton(poster_h, t)
                            } else if let Some(err) =
                                app.person_drawer_error.as_deref().filter(|_| profile.is_none())
                            {
                                render_person_error_state(
                                    err,
                                    app.person_drawer_query.clone(),
                                    t,
                                    cx,
                                )
                            } else if let Some(prof) = profile {
                                render_person_profile_body(app, prof, poster_h, t, cx)
                            } else {
                                render_person_loading_skeleton(poster_h, t)
                            }),
                    ),
            )
            .into_any_element(),
    )
}

fn render_person_header(
    app: &AetherApp,
    profile: Option<&PersonProfile>,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let display_name = profile
        .map(|p| p.name.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| app.person_drawer_query.clone());
    let initials = profile
        .map(PersonProfile::initials)
        .unwrap_or_else(|| query_initials(&app.person_drawer_query));
    let portrait_url = profile.and_then(|p| p.portrait.clone());

    let professions_line = profile
        .map(|p| p.professions_tr.join(" · "))
        .filter(|s| !s.trim().is_empty());

    let meta_subline = profile.and_then(|p| {
        let mut parts: Vec<String> = Vec::new();
        if let Some(ref y) = p.birth_year {
            if !y.trim().is_empty() {
                parts.push(format!("Doğum {}", y.trim()));
            }
        }
        if !p.credits.is_empty() {
            parts.push(format!("{} yapım", p.credits.len()));
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join(" · "))
        }
    });

    let hover_bg = t.bg_control_hover;
    let hover_border = t.border_strong;
    let fallback_bg = t.bg_elevated;
    let initials_fg = t.text_secondary;
    let initials_sz = t.s(22.0);

    let portrait_el: AnyElement = if let Some(url) = portrait_url {
        let init_load = initials.clone();
        let init_fb = initials.clone();
        img(url)
            .size_full()
            .rounded_full()
            .object_fit(ObjectFit::Cover)
            .with_loading(move || {
                render_monogram_fill(&init_load, fallback_bg, initials_fg, initials_sz)
            })
            .with_fallback(move || {
                render_monogram_fill(&init_fb, fallback_bg, initials_fg, initials_sz)
            })
            .into_any_element()
    } else {
        render_monogram_fill(&initials, fallback_bg, initials_fg, initials_sz)
    };

    div()
        .w_full()
        .px(t.s(22.0))
        .pt(t.s(20.0))
        .pb(t.s(18.0))
        .border_b_1()
        .border_color(t.border_hairline)
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(t.s(14.0))
        // Left: 72x72 circular portrait + Person identity block
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(16.0))
                .child(
                    div()
                        .w(t.s(72.0))
                        .h(t.s(72.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(t.bg_elevated)
                        .border_1()
                        .border_color(t.border_subtle)
                        .overflow_hidden()
                        .child(portrait_el),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.5))
                        .child(
                            div()
                                .text_size(t.s(21.0))
                                .line_height(t.s(25.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(t.text_primary)
                                .line_clamp(2)
                                .text_ellipsis()
                                .child(display_name),
                        )
                        .when_some(professions_line, |col, profs| {
                            col.child(
                                div()
                                    .text_size(t.s(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_secondary)
                                    .truncate()
                                    .child(profs),
                            )
                        })
                        .when_some(meta_subline, |col, meta| {
                            col.child(
                                div()
                                    .text_size(t.s(11.5))
                                    .text_color(t.text_muted)
                                    .truncate()
                                    .child(meta),
                            )
                        })
                        .when(app.person_drawer_loading && profile.is_none(), |col| {
                            col.child(
                                div()
                                    .text_size(t.s(12.0))
                                    .text_color(t.text_muted)
                                    .child("Filmografi yükleniyor..."),
                            )
                        }),
                ),
        )
        // Right: Circular X close button
        .child(
            div()
                .id("person-drawer-close-btn")
                .w(t.s(32.0))
                .h(t.s(32.0))
                .flex_shrink_0()
                .rounded_full()
                .bg(t.bg_control)
                .border_1()
                .border_color(t.border_hairline)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.close_person_drawer(cx);
                }))
                .child(icon_close(t.s(12.0), t.text_secondary)),
        )
        .into_any_element()
}

fn render_monogram_fill(
    initials: &str,
    bg: gpui::Rgba,
    fg: gpui::Rgba,
    sz: Pixels,
) -> AnyElement {
    div()
        .size_full()
        .rounded_full()
        .bg(bg)
        .flex()
        .items_center()
        .justify_center()
        .text_size(sz)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .child(initials.to_string())
        .into_any_element()
}

fn render_person_profile_body(
    app: &AetherApp,
    profile: &PersonProfile,
    poster_h: Pixels,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let clean_bio = profile
        .bio
        .as_deref()
        .map(sanitize_synopsis_source)
        .filter(|s| !s.is_empty());

    let total_count = profile.credits.len();
    let movies_count = profile
        .credits
        .iter()
        .filter(|c| !c.media_type.eq_ignore_ascii_case("series"))
        .count();
    let series_count = profile
        .credits
        .iter()
        .filter(|c| c.media_type.eq_ignore_ascii_case("series"))
        .count();

    let filtered: Vec<&PersonCredit> = profile
        .credits
        .iter()
        .filter(|c| match app.person_drawer_filter {
            PersonCreditsFilter::All => true,
            PersonCreditsFilter::Movies => !c.media_type.eq_ignore_ascii_case("series"),
            PersonCreditsFilter::Series => c.media_type.eq_ignore_ascii_case("series"),
        })
        .collect();

    let mut body = div()
        .w_full()
        .flex()
        .flex_col();

    // 1. Expandable Turkish Bio
    if let Some(raw_bio) = clean_bio {
        let display_bio = decode_html_entities(&app.display_text_tr(&raw_bio));
        let has_tr = app.has_turkish_translation(&raw_bio);
        let is_expandable = display_bio.chars().count() > 165 || display_bio.contains('\n');
        let expanded = app.person_drawer_bio_expanded;
        let text_primary = t.text_primary;
        let control_hover = t.bg_control_hover;

        let bio_text = if expanded {
            div()
                .w_full()
                .text_size(t.s(13.0))
                .line_height(t.s(20.0))
                .text_color(rgba(0xf5f5f7dc))
                .child(display_bio)
        } else {
            div()
                .w_full()
                .text_size(t.s(13.0))
                .line_height(t.s(20.0))
                .text_color(rgba(0xf5f5f7dc))
                .line_clamp(3)
                .text_ellipsis()
                .child(display_bio)
        };

        body = body.child(
            div()
                .w_full()
                .px(t.s(22.0))
                .py(t.s(16.0))
                .border_b_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(bio_text)
                .when(is_expandable || has_tr, |col| {
                    col.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(t.s(12.0))
                            .when(is_expandable, |row| {
                                row.child(
                                    div()
                                        .id("person-bio-expand-toggle")
                                        .px(px(5.0))
                                        .py(px(2.0))
                                        .ml(px(-5.0))
                                        .rounded(px(5.0))
                                        .text_size(t.s(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_secondary)
                                        .cursor_pointer()
                                        .hover(move |s| {
                                            s.bg(control_hover).text_color(text_primary)
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_person_bio_expanded(cx);
                                        }))
                                        .child(if expanded {
                                            "Daha Az"
                                        } else {
                                            "Devamını Oku"
                                        }),
                                )
                            })
                            .when(has_tr, |row| {
                                row.child(
                                    div()
                                        .id("person-bio-lang-toggle")
                                        .px(px(5.0))
                                        .py(px(2.0))
                                        .rounded(px(5.0))
                                        .text_size(t.s(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_muted)
                                        .cursor_pointer()
                                        .hover(move |s| {
                                            s.bg(control_hover).text_color(text_primary)
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_show_original_text(cx);
                                        }))
                                        .child(if app.show_original_text {
                                            "Türkçeyi Göster"
                                        } else {
                                            "Orijinal"
                                        }),
                                )
                            }),
                    )
                }),
        );
    }

    // 2. Borderless Underline Filter Tabs (`Tümü | Filmler | Diziler` with counts)
    body = body.child(
        div()
            .w_full()
            .px(t.s(22.0))
            .pt(t.s(10.0))
            .border_b_1()
            .border_color(t.border_hairline)
            .flex()
            .flex_row()
            .items_center()
            .gap(t.s(18.0))
            .children(PersonCreditsFilter::ALL.iter().copied().map(|filter| {
                let active = app.person_drawer_filter == filter;
                let count = match filter {
                    PersonCreditsFilter::All => total_count,
                    PersonCreditsFilter::Movies => movies_count,
                    PersonCreditsFilter::Series => series_count,
                };
                render_text_tab(
                    SharedString::from(format!("person-filter-{filter:?}")),
                    filter.label_tr(),
                    Some(count),
                    active,
                    t,
                    move |this, _, _, cx| {
                        this.set_person_drawer_filter(filter, cx);
                    },
                    cx,
                )
            })),
    );

    // 3. 3-Column Compact Filmography Poster Grid
    let grid_section = if filtered.is_empty() {
        let hover_bg = t.bg_control_hover;
        let show_all_btn = app.person_drawer_filter != PersonCreditsFilter::All;
        div()
            .w_full()
            .px(t.s(22.0))
            .py(t.s(44.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(t.s(10.0))
            .child(
                div()
                    .text_size(t.s(13.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.text_secondary)
                    .child("Bu kategoride yapım bulunamadı."),
            )
            .when(show_all_btn, |el| {
                el.child(
                    div()
                        .id("person-filter-reset-all")
                        .h(t.s(30.0))
                        .px(t.s(12.0))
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
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_person_drawer_filter(PersonCreditsFilter::All, cx);
                        }))
                        .child("Tümünü Göster"),
                )
            })
            .into_any_element()
    } else {
        let mut rows: Vec<AnyElement> = Vec::new();
        for (row_idx, chunk) in filtered.chunks(3).enumerate() {
            let missing_slots = 3usize.saturating_sub(chunk.len());
            let mut row = div()
                .w_full()
                .flex()
                .flex_row()
                .items_start()
                .gap(t.s(14.0));

            for (col_idx, credit) in chunk.iter().enumerate() {
                let idx = row_idx * 3 + col_idx;
                row = row.child(render_person_credit_card(credit, idx, poster_h, t, cx));
            }
            for _ in 0..missing_slots {
                row = row.child(div().flex_1().min_w_0());
            }
            rows.push(row.into_any_element());
        }

        div()
            .w_full()
            .px(t.s(22.0))
            .pt(t.s(18.0))
            .pb(t.s(28.0))
            .flex()
            .flex_col()
            .gap(t.s(20.0))
            .children(rows)
            .into_any_element()
    };

    body.child(grid_section).into_any_element()
}

fn render_person_credit_card(
    credit: &PersonCredit,
    idx: usize,
    poster_h: Pixels,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let title = decode_html_entities(credit.title.trim());
    let facts_line = format_credit_facts_line(credit);
    let role_subline = format_credit_role_subline(credit);
    let credit_click = credit.clone();

    let card_radius = t.card_radius();
    let fallback_bg = t.bg_elevated;
    let fallback_fg = t.text_muted;
    let fallback_title = title.clone();

    let poster_artwork: AnyElement = if let Some(url) = credit.poster.clone() {
        let fb_title = fallback_title.clone();
        img(url)
            .size_full()
            .rounded(card_radius)
            .object_fit(ObjectFit::Cover)
            .with_loading(move || {
                div()
                    .size_full()
                    .rounded(card_radius)
                    .bg(fallback_bg)
                    .into_any_element()
            })
            .with_fallback(move || {
                render_poster_title_fallback(&fb_title, fallback_bg, fallback_fg, card_radius)
            })
            .into_any_element()
    } else {
        render_poster_title_fallback(&fallback_title, fallback_bg, fallback_fg, card_radius)
    };

    div()
        .id(SharedString::from(format!(
            "person-credit-{idx}-{}",
            credit.id
        )))
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(t.s(7.0))
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.open_detail_from_person_credit(&credit_click, cx);
        }))
        // 2:3 Compact Poster Artwork (borderless at rest, luminous hairline on hover)
        .child(
            div()
                .w_full()
                .h(poster_h)
                .rounded(t.card_radius())
                .bg(t.bg_elevated)
                .border_1()
                .border_color(rgba(0xffffff0e))
                .overflow_hidden()
                .hover(|s| s.border_color(rgba(0xffffff42)))
                .child(poster_artwork),
        )
        // Editorial Metadata Footer (ZERO card box!)
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .px(px(1.0))
                .child(
                    div()
                        .w_full()
                        .text_size(t.s(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_primary)
                        .truncate()
                        .child(title),
                )
                .child(
                    div()
                        .w_full()
                        .text_size(t.s(11.0))
                        .text_color(t.text_muted)
                        .truncate()
                        .child(facts_line),
                )
                .when_some(role_subline, |col, role| {
                    col.child(
                        div()
                            .w_full()
                            .text_size(t.s(11.0))
                            .text_color(t.text_secondary)
                            .truncate()
                            .child(role),
                    )
                }),
        )
        .into_any_element()
}

fn render_poster_title_fallback(
    title: &str,
    fallback_bg: gpui::Rgba,
    fallback_fg: gpui::Rgba,
    radius: Pixels,
) -> AnyElement {
    div()
        .size_full()
        .rounded(radius)
        .bg(fallback_bg)
        .p(px(10.0))
        .flex()
        .items_end()
        .child(
            div()
                .w_full()
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fallback_fg)
                .line_clamp(3)
                .text_ellipsis()
                .child(title.to_string()),
        )
        .into_any_element()
}

fn render_person_loading_skeleton(poster_h: Pixels, t: &ThemeTokens) -> AnyElement {
    let mut rows: Vec<AnyElement> = Vec::new();
    for _ in 0..2 {
        let mut row = div()
            .w_full()
            .flex()
            .flex_row()
            .items_start()
            .gap(t.s(14.0));
        for _ in 0..3 {
            row = row.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(t.s(7.0))
                    .child(
                        div()
                            .w_full()
                            .h(poster_h)
                            .rounded(t.card_radius())
                            .bg(t.bg_elevated),
                    )
                    .child(
                        div()
                            .w(gpui::relative(0.82))
                            .h(t.s(12.0))
                            .rounded(px(4.0))
                            .bg(t.bg_surface),
                    )
                    .child(
                        div()
                            .w(gpui::relative(0.56))
                            .h(t.s(10.0))
                            .rounded(px(4.0))
                            .bg(t.bg_elevated),
                    ),
            );
        }
        rows.push(row.into_any_element());
    }

    div()
        .w_full()
        .px(t.s(22.0))
        .py(t.s(18.0))
        .flex()
        .flex_col()
        .gap(t.s(20.0))
        // Bio skeleton lines
        .child(
            div()
                .w_full()
                .pb(t.s(16.0))
                .border_b_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_col()
                .gap(px(7.0))
                .child(
                    div()
                        .w(gpui::relative(0.96))
                        .h(t.s(12.0))
                        .rounded(px(4.0))
                        .bg(t.bg_elevated),
                )
                .child(
                    div()
                        .w(gpui::relative(0.88))
                        .h(t.s(12.0))
                        .rounded(px(4.0))
                        .bg(t.bg_elevated),
                )
                .child(
                    div()
                        .w(gpui::relative(0.64))
                        .h(t.s(12.0))
                        .rounded(px(4.0))
                        .bg(t.bg_elevated),
                ),
        )
        // Tabs skeleton
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(18.0))
                .child(div().w(t.s(54.0)).h(t.s(14.0)).rounded(px(4.0)).bg(t.bg_surface))
                .child(div().w(t.s(60.0)).h(t.s(14.0)).rounded(px(4.0)).bg(t.bg_elevated))
                .child(div().w(t.s(56.0)).h(t.s(14.0)).rounded(px(4.0)).bg(t.bg_elevated)),
        )
        // 2x3 Poster skeleton grid
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(t.s(20.0))
                .children(rows),
        )
        .into_any_element()
}

fn render_person_error_state(
    err: &str,
    retry_query: String,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let cta_hover = t.cta_bg_hover;

    div()
        .w_full()
        .px(t.s(26.0))
        .py(t.s(64.0))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(t.s(12.0))
        .child(
            div()
                .text_size(t.s(15.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.text_primary)
                .child("Filmografi yüklenemedi"),
        )
        .child(
            div()
                .max_w(t.s(360.0))
                .text_center()
                .text_size(t.s(12.0))
                .line_height(t.s(18.0))
                .text_color(t.text_secondary)
                .child(err.to_string()),
        )
        .child(
            div()
                .id("person-drawer-retry-btn")
                .mt(t.s(4.0))
                .h(t.s(34.0))
                .px(t.s(18.0))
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
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_person_drawer(retry_query.clone(), cx);
                }))
                .child("Tekrar Dene"),
        )
        .into_any_element()
}
