use gpui::{div, prelude::*, px, rgba, AnyElement, Context, FontWeight, SharedString};

use crate::api::reviews::{format_vote_count_tr, UserReview};
use crate::app::AetherApp;
use crate::core::translate::{decode_html_entities, is_likely_turkish};
use crate::ui::theme::ThemeTokens;
use crate::ui::{icon_eye_off, truncate_words};

fn ordered_reviews_for<'a>(
    app: &'a AetherApp,
    raw_id: &str,
    max_items: usize,
) -> Vec<&'a UserReview> {
    app.reviews_for_id(raw_id)
        .map(|b| {
            let mut non_spoilers: Vec<&UserReview> =
                b.reviews.iter().filter(|r| !r.spoiler).collect();
            let mut spoilers: Vec<&UserReview> = b.reviews.iter().filter(|r| r.spoiler).collect();
            non_spoilers.append(&mut spoilers);
            non_spoilers.into_iter().take(max_items).collect()
        })
        .unwrap_or_default()
}

/// Formats an ISO date string (`"2026-04-10"` or `"2025-11-19T12:00:00Z"`) into concise
/// Turkish calendar notation (`"10 Nis 2026"`, `"19 Kas 2025"`).
pub fn format_date_tr(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let date_part = trimmed.get(..10).unwrap_or(trimmed);
    let mut parts = date_part.split('-');
    if let (Some(y), Some(m), Some(d)) = (parts.next(), parts.next(), parts.next()) {
        if let (Ok(day), Ok(month)) = (d.parse::<u32>(), m.parse::<u32>()) {
            let month_tr = match month {
                1 => "Oca",
                2 => "Şub",
                3 => "Mar",
                4 => "Nis",
                5 => "May",
                6 => "Haz",
                7 => "Tem",
                8 => "Ağu",
                9 => "Eyl",
                10 => "Eki",
                11 => "Kas",
                12 => "Ara",
                _ => return date_part.to_string(),
            };
            return format!("{day} {month_tr} {y}");
        }
    }
    date_part.to_string()
}

fn build_reviews_header_inner(
    app: &AetherApp,
    raw_id: &str,
    show_heading: bool,
    max_items: usize,
    editorial: bool,
    t: &ThemeTokens,
) -> Option<AnyElement> {
    let bundle = app.reviews_for_id(raw_id);
    let ordered = ordered_reviews_for(app, raw_id, max_items);
    let has_untranslated_visible = app.config.auto_translate_tr
        && ordered
            .iter()
            .any(|r| !r.translated && !is_likely_turkish(&r.body_original));
    let show_translating =
        !ordered.is_empty() && has_untranslated_visible && app.is_reviews_translating_for(raw_id);

    let aggregate_label: Option<String> = bundle.and_then(|b| {
        let mut parts = Vec::new();
        if let Some(avg) = b.aggregate_rating {
            parts.push(format!("IMDb {avg:.1}"));
        }
        if let Some(votes) = b.vote_count.filter(|&v| v > 0) {
            parts.push(format_vote_count_tr(votes));
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    });

    if !show_heading && aggregate_label.is_none() && !show_translating {
        return None;
    }

    Some(
        div()
            .flex()
            .flex_row()
            .items_baseline()
            .justify_between()
            .gap(t.s(12.0))
            .child(
                div()
                    .text_size(if editorial { t.s(19.0) } else { t.s(14.0) })
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text_primary)
                    .child(if show_heading {
                        "İzleyici Yorumları"
                    } else {
                        "Öne Çıkan Yorumlar"
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(t.s(10.0))
                    .when(show_translating, |hdr| {
                        hdr.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(t.accent))
                                .child(
                                    div()
                                        .text_size(t.s(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_muted)
                                        .child("Türkçeye çevriliyor..."),
                                ),
                        )
                    })
                    .when_some(aggregate_label, |hdr, agg| {
                        hdr.child(
                            div()
                                .text_size(if editorial { t.s(12.5) } else { t.s(11.5) })
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_muted)
                                .child(agg),
                        )
                    }),
            )
            .into_any_element(),
    )
}

/// Renders the clean editorial reviews header (`İzleyici Yorumları` + subtle translating indicator
/// ONLY while translating + `IMDb X.X · XXXB oy`).
pub fn render_reviews_header(
    app: &AetherApp,
    raw_id: &str,
    show_heading: bool,
    max_items: usize,
    t: &ThemeTokens,
) -> Option<AnyElement> {
    build_reviews_header_inner(app, raw_id, show_heading, max_items, false, t)
}

/// Renders only the review list body (loading skeleton, empty state, or spoiler-free-first rows)
/// with an explicit element ID `scope` so Hover Stage, Quick-Preview, and Detail never collide.
pub fn render_reviews_list(
    app: &AetherApp,
    raw_id: &str,
    max_items: usize,
    compact: bool,
    scope: &str,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    render_reviews_list_with_layout(app, raw_id, max_items, compact, false, scope, t, cx)
}

#[allow(clippy::too_many_arguments)]
fn render_reviews_list_with_layout(
    app: &AetherApp,
    raw_id: &str,
    max_items: usize,
    compact: bool,
    two_column: bool,
    scope: &str,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let loading = app.is_reviews_loading_for(raw_id);
    let ordered_reviews = ordered_reviews_for(app, raw_id, max_items);

    if loading && ordered_reviews.is_empty() {
        render_reviews_loading_skeleton(app.config.auto_translate_tr, compact, two_column, t)
    } else if ordered_reviews.is_empty() {
        div()
            .py(if compact { t.s(10.0) } else { t.s(16.0) })
            .text_size(t.s(12.5))
            .text_color(t.text_muted)
            .child("Bu yapım için henüz izleyici yorumu bulunamadı.")
            .into_any_element()
    } else if two_column && ordered_reviews.len() > 1 {
        let mut left_col: Vec<&UserReview> = Vec::new();
        let mut right_col: Vec<&UserReview> = Vec::new();
        for (idx, rev) in ordered_reviews.into_iter().enumerate() {
            if idx % 2 == 0 {
                left_col.push(rev);
            } else {
                right_col.push(rev);
            }
        }
        let left_len = left_col.len();
        let right_len = right_col.len();

        div()
            .w_full()
            .flex()
            .flex_row()
            .items_start()
            .gap(t.s(36.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .children(left_col.into_iter().enumerate().map(|(idx, rev)| {
                        render_single_review_row(
                            app,
                            rev,
                            idx + 1 < left_len,
                            compact,
                            true,
                            scope,
                            t,
                            cx,
                        )
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .children(right_col.into_iter().enumerate().map(|(idx, rev)| {
                        render_single_review_row(
                            app,
                            rev,
                            idx + 1 < right_len,
                            compact,
                            true,
                            scope,
                            t,
                            cx,
                        )
                    })),
            )
            .into_any_element()
    } else {
        let total = ordered_reviews.len();
        div()
            .w_full()
            .flex()
            .flex_col()
            .children(ordered_reviews.into_iter().enumerate().map(|(idx, rev)| {
                render_single_review_row(
                    app,
                    rev,
                    idx + 1 < total,
                    compact,
                    !compact,
                    scope,
                    t,
                    cx,
                )
            }))
            .into_any_element()
    }
}

/// Renders the Apple TV+ editorial User Reviews section for Quick-Preview Sheet and narrow views.
/// - ZERO pill walls, ZERO nested boxes-in-boxes, ZERO Unicode emojis.
/// - Stably surfaces spoiler-free helpful reviews first while keeping spoiler-tagged reviews safely
///   veiled behind a 1-click reveal block.
#[allow(dead_code)]
pub fn render_reviews_section(
    app: &AetherApp,
    raw_id: &str,
    show_heading: bool,
    max_items: usize,
    compact: bool,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    render_reviews_section_scoped(app, raw_id, show_heading, max_items, compact, "rev", t, cx)
}

#[allow(clippy::too_many_arguments)]
pub fn render_reviews_section_scoped(
    app: &AetherApp,
    raw_id: &str,
    show_heading: bool,
    max_items: usize,
    compact: bool,
    scope: &str,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let header = render_reviews_header(app, raw_id, show_heading, max_items, t);
    let body = render_reviews_list(app, raw_id, max_items, compact, scope, t, cx);

    div()
        .flex()
        .flex_col()
        .gap(if compact { t.s(6.0) } else { t.s(10.0) })
        .when_some(header, |el, hdr| el.child(hdr))
        .child(body)
        .into_any_element()
}

/// Renders the spacious Detail-page editorial `İzleyici Yorumları` section:
/// - 2-column balanced hairline-divided editorial layout on wide screens (`two_column == true`)
/// - 1-column fallback on narrower windows
/// - ZERO double-bordered boxes, crisp typographic `9/10` rating, decoded HTML entities,
///   1-click spoiler veil, inline `Orijinal` / `TR` toggle, and `Devamını Oku`.
#[allow(clippy::too_many_arguments)]
pub fn render_reviews_editorial_section(
    app: &AetherApp,
    raw_id: &str,
    max_items: usize,
    two_column: bool,
    scope: &str,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let header = build_reviews_header_inner(app, raw_id, true, max_items, true, t);
    let body = render_reviews_list_with_layout(
        app,
        raw_id,
        max_items,
        false,
        two_column,
        scope,
        t,
        cx,
    );

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(t.s(14.0))
        .when_some(header, |el, hdr| el.child(hdr))
        .child(body)
        .into_any_element()
}

fn render_reviews_loading_skeleton(
    translating: bool,
    compact: bool,
    two_column: bool,
    t: &ThemeTokens,
) -> AnyElement {
    let build_card = |with_border: bool| {
        let mut el = div()
            .pb(if compact { t.s(9.0) } else { t.s(14.0) })
            .flex()
            .flex_col()
            .gap(px(7.0))
            .child(
                div()
                    .w(t.s(148.0))
                    .h(px(9.0))
                    .rounded(px(4.0))
                    .bg(t.bg_surface),
            )
            .child(
                div()
                    .w_full()
                    .h(px(10.0))
                    .rounded(px(4.0))
                    .bg(t.bg_surface),
            )
            .child(
                div()
                    .w(gpui::relative(0.78))
                    .h(px(10.0))
                    .rounded(px(4.0))
                    .bg(t.bg_surface),
            );
        if with_border {
            el = el.border_b_1().border_color(t.border_hairline);
        }
        el
    };

    div()
        .py(if compact { t.s(4.0) } else { t.s(6.0) })
        .flex()
        .flex_col()
        .gap(if compact { t.s(9.0) } else { t.s(14.0) })
        .child(
            div()
                .text_size(t.s(12.0))
                .text_color(t.text_muted)
                .child(if translating {
                    "IMDb yorumları getiriliyor ve Türkçeye çevriliyor..."
                } else {
                    "IMDb yorumları yükleniyor..."
                }),
        )
        .child(if two_column {
            div()
                .w_full()
                .flex()
                .flex_row()
                .gap(t.s(36.0))
                .child(div().flex_1().min_w_0().child(build_card(false)))
                .child(div().flex_1().min_w_0().child(build_card(false)))
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap(if compact { t.s(9.0) } else { t.s(12.0) })
                .child(build_card(true))
                .child(build_card(false))
                .into_any_element()
        })
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_single_review_row(
    app: &AetherApp,
    review: &UserReview,
    with_bottom_hairline: bool,
    compact: bool,
    editorial: bool,
    scope: &str,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let review_id = review.id.clone();
    let is_spoiler_masked = review.spoiler && !app.revealed_spoilers.contains(&review.id);
    let show_original = !app.config.auto_translate_tr
        || app.show_original_text
        || app.original_reviews.contains(&review.id);
    let is_expanded = app.expanded_reviews.contains(&review.id);

    let author_decoded = decode_html_entities(review.author.trim());
    let title_decoded = decode_html_entities(review.display_title(show_original).trim());
    let body_decoded = decode_html_entities(review.display_body(show_original).trim());

    let collapse_limit = if compact {
        168
    } else if editorial {
        280
    } else {
        225
    };
    let can_expand = body_decoded.chars().count() > collapse_limit;
    let body_display = if can_expand && !is_expanded {
        truncate_words(&body_decoded, collapse_limit)
    } else {
        body_decoded
    };

    let formatted_date = review
        .date
        .as_deref()
        .map(format_date_tr)
        .filter(|d| !d.is_empty());

    let text_primary = t.text_primary;
    let hover_control = t.bg_control_hover;

    let id_for_orig = review_id.clone();
    let id_for_spoiler = review_id.clone();
    let id_for_expand = review_id.clone();

    let mut container = div()
        .py(if compact {
            t.s(8.0)
        } else if editorial {
            t.s(14.0)
        } else {
            t.s(10.0)
        })
        .flex()
        .flex_col()
        .gap(if editorial { t.s(6.0) } else { px(4.0) });
    if with_bottom_hairline {
        container = container.border_b_1().border_color(t.border_hairline);
    }

    container
        // Header row: Author · crisp typographic 9/10 rating · muted date + quiet Orijinal / TR toggle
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
                        .flex()
                        .flex_row()
                        .items_baseline()
                        .gap(t.s(6.0))
                        .child(
                            div()
                                .text_size(if editorial { t.s(12.5) } else { t.s(12.0) })
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_primary)
                                .truncate()
                                .child(author_decoded),
                        )
                        .when_some(review.rating, |el, score| {
                            el.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(t.s(11.5))
                                    .text_color(t.text_muted)
                                    .child("·"),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(if editorial { t.s(12.0) } else { t.s(11.5) })
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if score >= 8 {
                                        t.status_warn
                                    } else {
                                        t.text_secondary
                                    })
                                    .child(format!("{score}/10")),
                            )
                        })
                        .when_some(formatted_date, |el, d| {
                            el.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(t.s(11.0))
                                    .text_color(t.text_muted)
                                    .child("·"),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(t.s(11.5))
                                    .text_color(t.text_muted)
                                    .child(d),
                            )
                        }),
                )
                .when(
                    !is_spoiler_masked && review.translated && app.config.auto_translate_tr,
                    |el| {
                        el.child(
                            div()
                                .id(SharedString::from(format!("{scope}-lang-{review_id}")))
                                .flex_shrink_0()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(5.0))
                                .text_size(t.s(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_muted)
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_control).text_color(text_primary))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_review_original(id_for_orig.clone(), cx);
                                }))
                                .child(if show_original { "TR" } else { "Orijinal" }),
                        )
                    },
                ),
        )
        // Spoiler Veil OR Editorial Headline + Body + Helpfulness
        .child(if is_spoiler_masked {
            div()
                .id(SharedString::from(format!("{scope}-spoiler-{review_id}")))
                .mt(px(2.0))
                .px(t.s(12.0))
                .py(if compact { t.s(8.0) } else { t.s(10.0) })
                .rounded(px(8.0))
                .bg(rgba(0xffffff07))
                .border_1()
                .border_color(t.border_hairline)
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(t.s(10.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover_control))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.reveal_review_spoiler(id_for_spoiler.clone(), cx);
                }))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(t.s(8.0))
                        .child(icon_eye_off(t.s(13.0), t.status_warn))
                        .child(
                            div()
                                .text_size(t.s(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_secondary)
                                .child("Spoiler içerir · Yorumu Göster"),
                        ),
                )
                .when(review.up_votes > 0, |el| {
                    el.child(
                        div()
                            .flex_shrink_0()
                            .text_size(t.s(10.5))
                            .text_color(t.text_muted)
                            .child(format!("{} faydalı", review.up_votes)),
                    )
                })
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap(if editorial { px(5.0) } else { px(4.0) })
                .when(!title_decoded.is_empty(), |el| {
                    el.child(
                        div()
                            .text_size(if editorial { t.s(13.5) } else { t.s(12.5) })
                            .line_height(if editorial { t.s(19.0) } else { t.s(17.5) })
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_primary)
                            .child(title_decoded),
                    )
                })
                .when(!body_display.is_empty(), |el| {
                    el.child(
                        div()
                            .text_size(if editorial { t.s(12.5) } else { t.s(12.0) })
                            .line_height(if compact {
                                t.s(17.0)
                            } else if editorial {
                                t.s(19.5)
                            } else {
                                t.s(18.0)
                            })
                            .text_color(t.text_secondary)
                            .child(body_display),
                    )
                })
                .when(can_expand || review.up_votes > 0, |el| {
                    el.child(
                        div()
                            .pt(px(2.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(t.s(10.0))
                            .child(if can_expand {
                                div()
                                    .id(SharedString::from(format!("{scope}-more-{review_id}")))
                                    .text_size(t.s(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_primary)
                                    .cursor_pointer()
                                    .hover(move |s| s.text_color(text_primary))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_review_expanded(id_for_expand.clone(), cx);
                                    }))
                                    .child(if is_expanded {
                                        "Daha Az Göster"
                                    } else {
                                        "Devamını Oku"
                                    })
                                    .into_any_element()
                            } else {
                                div().into_any_element()
                            })
                            .when(review.up_votes > 0, |mel| {
                                mel.child(
                                    div()
                                        .text_size(t.s(11.0))
                                        .text_color(t.text_muted)
                                        .child(format!("{} kişi faydalı buldu", review.up_votes)),
                                )
                            }),
                    )
                })
                .into_any_element()
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::format_date_tr;
    use crate::core::translate::decode_html_entities;

    #[test]
    fn formats_iso_review_dates_to_turkish() {
        assert_eq!(format_date_tr("2024-03-02"), "2 Mar 2024");
        assert_eq!(format_date_tr("2025-11-19T12:00:00Z"), "19 Kas 2025");
        assert_eq!(format_date_tr("2026-08-05"), "5 Ağu 2026");
        assert_eq!(format_date_tr(""), "");
    }

    #[test]
    fn decodes_cached_review_html_entities_cleanly() {
        assert_eq!(
            decode_html_entities("Jun&apos;ya Enoki &amp; &ldquo;Masterpiece&rdquo;"),
            "Jun'ya Enoki & \"Masterpiece\""
        );
    }
}
