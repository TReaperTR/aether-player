pub mod addons_settings;
pub mod calendar;
pub mod cinema_player;
pub mod command_palette;
pub mod detail;
pub mod discover;
pub mod downloads;
pub mod home;
pub mod hover_stage;
pub mod image_cache;
pub mod library;
pub mod person_drawer;
pub mod player_panel;
pub mod preview_drawer;
pub mod reviews;
pub mod scroll;
pub mod search;
pub mod shell;
pub mod theme;

use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use gpui::{
    canvas, deferred, div, img, linear_color_stop, linear_gradient, point, prelude::*, px, rgba,
    AnyElement, ClickEvent, Context, Div, FontWeight, MouseButton, MouseDownEvent, ObjectFit,
    PathBuilder, Pixels, Rgba, ScrollEvent, SharedString, Stateful, Window,
};

use crate::api::stremio::{metahub_poster_url, parse_meta_imdb, MetaSummary};
use crate::app::{ActiveInput, AetherApp, OpenDropdown};
use crate::ui::scroll::RAIL_ARROW_STEP_PX;
use crate::ui::theme::ThemeTokens;

/// Word-boundary UTF-8 text truncation helper so GPUI typography never slices words in half.
pub fn truncate_words(text: &str, max_chars: usize) -> String {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.chars().count() <= max_chars {
        return normalized;
    }
    let slice: String = normalized.chars().take(max_chars).collect();
    let trimmed = if let Some(last_space) = slice.rfind(' ') {
        if last_space >= (slice.len() * 3) / 5 {
            &slice[..last_space]
        } else {
            &slice
        }
    } else {
        &slice
    };
    let clean = trimmed.trim_end_matches(|c: char| matches!(c, ' ' | ',' | ';' | ':' | '-' | '.'));
    format!("{clean}...")
}

/// Cleans raw Cinemeta synopses so HTML entities are decoded and mid-word API truncations
/// (e.g. `"...terrible fu..."`) always end on a clean word boundary before translation or rendering.
pub fn sanitize_synopsis_source(raw: &str) -> String {
    let decoded = crate::core::translate::decode_html_entities(raw);
    let normalized = decoded.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = normalized.trim();
    if trimmed.chars().count() >= 180
        && (trimmed.ends_with("...") || trimmed.ends_with('\u{2026}'))
    {
        let body = trimmed
            .trim_end_matches("...")
            .trim_end_matches('\u{2026}')
            .trim_end();
        let ends_mid_word = body
            .chars()
            .last()
            .map(|c| c.is_alphanumeric())
            .unwrap_or(false);
        if ends_mid_word {
            if let Some(last_space) = body.rfind(' ') {
                let prefix = body[..last_space]
                    .trim_end_matches(|c: char| matches!(c, ' ' | ',' | ';' | ':' | '-'));
                return format!("{prefix}...");
            }
        }
    }
    trimmed.to_string()
}

/// Formats a UTC timestamp into a concise Turkish relative label ("Az önce", "4 dk önce", etc.).
pub fn format_relative_time_tr(dt: DateTime<Utc>) -> String {
    let secs = (Utc::now() - dt).num_seconds().max(0);
    if secs < 45 {
        "Az önce".to_string()
    } else if secs < 3600 {
        format!("{} dk önce", (secs / 60).max(1))
    } else if secs < 86_400 {
        format!("{} sa önce", secs / 3600)
    } else {
        format!("{} gün önce", secs / 86_400)
    }
}

/// Localizes common English Cinemeta/IMDb genre names into clean Turkish labels.
pub fn localize_genre_tr(genre: &str) -> &str {
    match genre.trim() {
        "Action" => "Aksiyon",
        "Adventure" => "Macera",
        "Drama" => "Dram",
        "Sci-Fi" | "Science Fiction" => "Bilim Kurgu",
        "Crime" => "Suç",
        "Thriller" => "Gerilim",
        "Comedy" => "Komedi",
        "Horror" => "Korku",
        "Fantasy" => "Fantastik",
        "Animation" => "Animasyon",
        "Mystery" => "Gizem",
        "Romance" => "Romantik",
        "Documentary" => "Belgesel",
        "War" => "Savaş",
        "History" => "Tarih",
        "Family" => "Aile",
        "Biography" => "Biyografi",
        "Music" | "Musical" => "Müzikal",
        "Sport" => "Spor",
        "Western" => "Western",
        "Reality-TV" => "Reality",
        other => other,
    }
}

/// Formats Cinemeta runtime strings (`"148 min"`, `"47 min"`, `"2h 28m"`) into consistent Turkish (`"2 sa 28 dk"`, `"47 dk"`).
pub fn format_runtime_tr(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(num_part) = lower
        .strip_suffix(" mins")
        .or_else(|| lower.strip_suffix(" min"))
        .or_else(|| lower.strip_suffix("m"))
        .map(str::trim)
    {
        if let Ok(mins) = num_part.parse::<u32>() {
            if mins >= 60 {
                let h = mins / 60;
                let m = mins % 60;
                return if m == 0 {
                    format!("{h} sa")
                } else {
                    format!("{h} sa {m} dk")
                };
            } else if mins > 0 {
                return format!("{mins} dk");
            }
        }
    }
    if let Some((h_part, rest)) = lower.split_once('h') {
        if let Ok(h) = h_part.trim().parse::<u32>() {
            let m_digits: String = rest.chars().filter(|c| c.is_ascii_digit()).collect();
            if let Ok(m) = m_digits.parse::<u32>() {
                return if m == 0 {
                    format!("{h} sa")
                } else {
                    format!("{h} sa {m} dk")
                };
            }
            return format!("{h} sa");
        }
    }
    trimmed.to_string()
}

// ============================================================================
// SHARED ANTI-AI-SLOP PRIMITIVES (Apple TV+ x Linear x Zed GPUI 0.3.0)
// ============================================================================

/// Configuration spec for the shared desktop-grade [`render_pro_text_input`] primitive.
///
/// Used across Search, Library filter, Discover topic, New Collection, Stremio login,
/// Custom Addon URL, and AI Settings so every input shares instant `on_mouse_down` focus,
/// `IBeam` cursor (`cursor_text`), a crisp unclipped `1.5px × 18px` caret, `Ctrl+A` selection
/// tint (`rgba(0xffffff24)`), and an optional circular `24×24` `X` clear button.
pub struct ProTextInputSpec<'a> {
    pub id: SharedString,
    pub target: ActiveInput,
    pub value: &'a str,
    pub placeholder: &'a str,
    pub focused: bool,
    pub selected_all: bool,
    pub masked: bool,
    pub height: Pixels,
    pub radius: Pixels,
    pub font_size: Pixels,
    pub px_pad: Pixels,
    pub bg: Option<Rgba>,
    pub bg_focused: Option<Rgba>,
    pub border: Option<Rgba>,
    pub leading_icon: Option<AnyElement>,
    pub show_clear_button: bool,
    pub close_dropdown_on_focus: bool,
}

impl<'a> ProTextInputSpec<'a> {
    pub fn new(
        id: impl Into<SharedString>,
        target: ActiveInput,
        value: &'a str,
        placeholder: &'a str,
        app: &AetherApp,
        t: &ThemeTokens,
    ) -> Self {
        Self {
            id: id.into(),
            target,
            value,
            placeholder,
            focused: app.active_input == target,
            selected_all: app.input_select_all,
            masked: false,
            height: t.s(38.0),
            radius: px(8.0),
            font_size: t.s(13.0),
            px_pad: t.s(12.0),
            bg: None,
            bg_focused: None,
            border: None,
            leading_icon: None,
            show_clear_button: true,
            close_dropdown_on_focus: true,
        }
    }

    pub fn height(mut self, height: Pixels) -> Self {
        self.height = height;
        self
    }

    pub fn radius(mut self, radius: Pixels) -> Self {
        self.radius = radius;
        self
    }

    pub fn font_size(mut self, font_size: Pixels) -> Self {
        self.font_size = font_size;
        self
    }

    pub fn px_pad(mut self, px_pad: Pixels) -> Self {
        self.px_pad = px_pad;
        self
    }

    pub fn bg(mut self, bg: Rgba) -> Self {
        self.bg = Some(bg);
        self
    }

    pub fn bg_focused(mut self, bg: Rgba) -> Self {
        self.bg_focused = Some(bg);
        self
    }

    pub fn border(mut self, border: Rgba) -> Self {
        self.border = Some(border);
        self
    }

    pub fn masked(mut self, masked: bool) -> Self {
        self.masked = masked;
        self
    }

    pub fn leading_icon(mut self, icon: AnyElement) -> Self {
        self.leading_icon = Some(icon);
        self
    }

    pub fn show_clear_button(mut self, show: bool) -> Self {
        self.show_clear_button = show;
        self
    }

    pub fn close_dropdown_on_focus(mut self, close: bool) -> Self {
        self.close_dropdown_on_focus = close;
        self
    }
}

/// Renders a desktop-grade GPUI text input box returning `Stateful<Div>` so callers can
/// chain width/flex sizing or trailing inline buttons (e.g., `Ara` / `Kur`) directly on it.
///
/// Clicking the clear button calls `AetherApp::clear_input_field(target, Some(window), cx)`
/// automatically while preserving focus. Use [`render_pro_text_input_with_clear`] when
/// custom clear behavior is required.
pub fn render_pro_text_input(
    spec: ProTextInputSpec<'_>,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> Stateful<Div> {
    render_pro_text_input_inner(spec, t, None, cx)
}

/// Variant of [`render_pro_text_input`] allowing a custom clear-button callback.
pub fn render_pro_text_input_with_clear(
    spec: ProTextInputSpec<'_>,
    t: &ThemeTokens,
    on_clear: impl Fn(&mut AetherApp, &mut Window, &mut Context<AetherApp>) + 'static,
    cx: &mut Context<AetherApp>,
) -> Stateful<Div> {
    render_pro_text_input_inner(spec, t, Some(Box::new(on_clear)), cx)
}

type ClearInputCallback =
    Box<dyn Fn(&mut AetherApp, &mut Window, &mut Context<AetherApp>) + 'static>;

fn render_pro_text_input_inner(
    spec: ProTextInputSpec<'_>,
    t: &ThemeTokens,
    on_clear: Option<ClearInputCallback>,
    cx: &mut Context<AetherApp>,
) -> Stateful<Div> {
    let ProTextInputSpec {
        id,
        target,
        value,
        placeholder,
        focused,
        selected_all,
        masked,
        height,
        radius,
        font_size,
        px_pad,
        bg,
        bg_focused,
        border,
        leading_icon,
        show_clear_button,
        close_dropdown_on_focus,
    } = spec;

    let is_empty = value.is_empty();
    let display_text = if is_empty {
        String::new()
    } else if masked {
        "\u{2022}".repeat(value.chars().count())
    } else {
        value.to_string()
    };
    let placeholder_ss = SharedString::from(placeholder.to_string());
    let clear_btn_id = SharedString::from(format!("{id}-clear-btn"));
    let caret_h = px(t.s(18.0).as_f32().min((height.as_f32() - 10.0).max(12.0)));
    let caret_color = t.text_primary;

    let rest_bg = bg.unwrap_or(t.bg_control);
    let focus_bg = bg_focused.unwrap_or_else(|| bg.unwrap_or(t.bg_elevated));
    let rest_border = border.unwrap_or(t.border_subtle);
    let hover_border = t.border_strong;

    let make_caret = move || {
        div()
            .flex_shrink_0()
            .w(px(1.5))
            .h(caret_h)
            .rounded(px(1.0))
            .bg(caret_color)
    };

    let text_viewport = if is_empty {
        div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .when(focused, |el| el.child(make_caret()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(font_size)
                    .text_color(t.text_muted)
                    .child(placeholder_ss),
            )
    } else {
        let highlight = selected_all && focused;
        div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .flex_row()
            .items_center()
            .child(
                div()
                    .max_w_full()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(1.5))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .rounded(px(4.0))
                            .when(highlight, |el| el.bg(rgba(0xffffff24)).px(px(3.0)))
                            .text_size(font_size)
                            .text_color(t.text_primary)
                            .child(display_text),
                    )
                    .when(focused, |el| el.child(make_caret())),
            )
    };

    div()
        .id(id)
        .h(height)
        .px(px_pad)
        .rounded(radius)
        .bg(if focused { focus_bg } else { rest_bg })
        .border_1()
        .border_color(if focused { t.border_focus } else { rest_border })
        .flex()
        .flex_row()
        .items_center()
        .gap(t.s(10.0))
        .cursor_text()
        .when(!focused, |el| el.hover(move |s| s.border_color(hover_border)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                if close_dropdown_on_focus {
                    this.close_dropdown(cx);
                }
                this.focus_input(target, window, cx);
            }),
        )
        .when_some(leading_icon, |el, icon| el.child(icon))
        .child(text_viewport)
        .when(show_clear_button && !is_empty, |el| {
            let clear_cb = on_clear;
            el.child(
                div()
                    .id(clear_btn_id)
                    .flex_shrink_0()
                    .w(t.s(24.0))
                    .h(t.s(24.0))
                    .rounded_full()
                    .bg(rgba(0xffffff12))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(0xffffff24)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            if let Some(ref cb) = clear_cb {
                                cb(this, window, cx);
                            } else {
                                this.clear_input_field(target, Some(window), cx);
                            }
                        }),
                    )
                    .child(icon_close(t.s(10.0), t.text_secondary)),
            )
        })
}

/// Transparent full-window click-catcher placed at deferred priority 1 whenever a floating
/// dropdown popover is open, dismissing it cleanly on outside click without clicking posters below.
pub fn render_dropdown_backdrop(
    app: &AetherApp,
    cx: &mut Context<AetherApp>,
) -> Option<AnyElement> {
    if matches!(
        app.open_dropdown,
        OpenDropdown::None | OpenDropdown::StremioEmailModal | OpenDropdown::LibraryStatsModal
    ) {
        return None;
    }

    Some(
        deferred(
            div()
                .id("aether-dropdown-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.close_dropdown(cx);
                    }),
                ),
        )
        .with_priority(1)
        .into_any_element(),
    )
}

/// Linear / Apple TV+ borderless text tab with crisp 2px bottom highlight bar (ZERO oval pills!).
pub fn render_text_tab(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    count: Option<usize>,
    active: bool,
    t: &ThemeTokens,
    on_click: impl Fn(&mut AetherApp, &ClickEvent, &mut Window, &mut Context<AetherApp>) + 'static,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let label_ss: SharedString = label.into();
    let text_hover = t.text_primary;

    div()
        .id(id.into())
        .relative()
        .flex_shrink_0()
        .h(t.s(34.0))
        .px(t.s(4.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .cursor_pointer()
        .text_color(if active {
            t.text_primary
        } else {
            t.text_secondary
        })
        .hover(move |s| s.text_color(text_hover))
        .on_click(cx.listener(on_click))
        .child(
            div()
                .text_size(t.s(13.0))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .child(label_ss),
        )
        .when_some(count, |el, n| {
            el.child(
                div()
                    .text_size(t.s(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if active {
                        t.text_secondary
                    } else {
                        t.text_muted
                    })
                    .child(n.to_string()),
            )
        })
        .when(active, |el| {
            el.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(2.0))
                    .rounded_full()
                    .bg(t.cta_bg),
            )
        })
        .into_any_element()
}

/// Quiet 34px Zed / shadcn dropdown trigger (`rounded(8px)`, subtle 1px hairline, crisp chevron).
/// Never uses oval `999px` pill styling; shows tiny accent dot + count ONLY when `active_count > 0`.
#[allow(clippy::too_many_arguments)]
pub fn render_dropdown_trigger(
    id: impl Into<SharedString>,
    prefix: Option<&'static str>,
    value: impl Into<SharedString>,
    active_count: Option<usize>,
    is_open: bool,
    is_non_default: bool,
    t: &ThemeTokens,
    on_click: impl Fn(&mut AetherApp, &ClickEvent, &mut Window, &mut Context<AetherApp>) + 'static,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let val_ss: SharedString = value.into();
    let count_badge = active_count.filter(|&c| c > 0);
    let hover_bg = t.bg_control_hover;
    let hover_border = t.border_strong;

    div()
        .id(id.into())
        .flex_shrink_0()
        .h(t.s(34.0))
        .px(t.s(11.0))
        .rounded(px(8.0))
        .bg(if is_open {
            t.bg_control_hover
        } else if is_non_default {
            rgba(0xffffff0f)
        } else {
            t.bg_control
        })
        .border_1()
        .border_color(if is_open || is_non_default {
            t.border_strong
        } else {
            t.border_hairline
        })
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
            }),
        )
        .on_click(cx.listener(on_click))
        .when_some(prefix, |el, pref| {
            el.child(
                div()
                    .text_size(t.s(12.0))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(t.text_secondary)
                    .child(pref),
            )
        })
        .child(
            div()
                .max_w(t.s(132.0))
                .truncate()
                .text_size(t.s(12.5))
                .font_weight(if is_open || is_non_default {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(t.text_primary)
                .child(val_ss),
        )
        .when_some(count_badge, |el, count| {
            el.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .pl(px(2.0))
                    .child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(t.accent))
                    .child(
                        div()
                            .text_size(t.s(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_primary)
                            .child(count.to_string()),
                    ),
            )
        })
        .child(icon_chevron_down(
            t.s(11.0),
            if is_open {
                t.text_primary
            } else {
                t.text_secondary
            },
        ))
        .into_any_element()
}

/// Anchored floating frosted popover container rendered via GPUI 0.3.0 `deferred(...).with_priority(2)`
/// so it floats crisp and unclipped above scrollable poster grids and the priority-1 click catcher.
pub fn render_popover_menu(
    id: impl Into<SharedString>,
    width: Pixels,
    align_right: bool,
    t: &ThemeTokens,
    content: AnyElement,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let mut panel = div()
        .id(id.into())
        .absolute()
        .top(t.s(40.0))
        .w(width)
        .rounded(px(12.0))
        .bg(t.bg_popover)
        .border_1()
        .border_color(t.border_strong)
        .shadow(t.popover_shadow())
        .p(px(6.0))
        .occlude()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
            }),
        )
        .child(content);

    panel = if align_right {
        panel.right_0()
    } else {
        panel.left_0()
    };

    deferred(panel).with_priority(2).into_any_element()
}

/// Clean 32px menu row inside a floating popover, showing a crisp vector checkmark when selected.
pub fn render_popover_item(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    selected: bool,
    t: &ThemeTokens,
    on_click: impl Fn(&mut AetherApp, &ClickEvent, &mut Window, &mut Context<AetherApp>) + 'static,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let label_ss: SharedString = label.into();
    let hover_bg = t.bg_surface_hover;

    div()
        .id(id.into())
        .w_full()
        .h(t.s(32.0))
        .px(t.s(10.0))
        .rounded(px(7.0))
        .bg(if selected {
            rgba(0xffffff16)
        } else {
            rgba(0x00000000)
        })
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .on_click(cx.listener(on_click))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(t.s(12.5))
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if selected {
                    t.text_primary
                } else {
                    rgba(0xe8edf5d8)
                })
                .child(label_ss),
        )
        .when(selected, |el| el.child(icon_check(t.s(12.0), t.cta_bg)))
        .into_any_element()
}

/// Conditional removable active-filter chip — ONLY rendered when a non-default filter is active.
pub fn render_active_filter_chip(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    t: &ThemeTokens,
    on_remove: impl Fn(&mut AetherApp, &ClickEvent, &mut Window, &mut Context<AetherApp>) + 'static,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let label_ss: SharedString = label.into();
    let hover_bg = t.bg_surface_hover;

    div()
        .id(id.into())
        .flex_shrink_0()
        .h(t.s(26.0))
        .px(t.s(10.0))
        .rounded(t.pill_radius())
        .bg(rgba(0xffffff0f))
        .border_1()
        .border_color(t.border_subtle)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .on_click(cx.listener(on_remove))
        .child(
            div()
                .text_size(t.s(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text_primary)
                .child(label_ss),
        )
        .child(icon_close(t.s(9.5), t.text_muted))
        .into_any_element()
}

/// Formats a positive integer with Turkish thousands dots (e.g. `1240` -> `"1.240"`).
pub fn format_tr_number(n: u64) -> String {
    let raw = n.to_string();
    let len = raw.len();
    if len <= 3 {
        return raw;
    }
    let mut out = String::with_capacity(len + (len - 1) / 3);
    for (idx, ch) in raw.chars().enumerate() {
        if idx > 0 && (len - idx) % 3 == 0 {
            out.push('.');
        }
        out.push(ch);
    }
    out
}

/// Computes the Swiss column count for responsive full-viewport poster grids across
/// 1440px, 1920px, 2048px (2560@125% DPI), and 2560px monitors with zero dead right gutter.
pub fn compute_responsive_grid_columns(viewport_w: f32, t: &ThemeTokens) -> usize {
    let effective_vw = if viewport_w.is_finite() && viewport_w >= 400.0 {
        viewport_w
    } else {
        1440.0
    };
    let sidebar_w = (204.0 * t.factor).round();
    let horiz_pad = 2.0 * (28.0 * t.factor).round();
    let gap = (16.0 * t.factor).round();
    let avail = (effective_vw - sidebar_w - horiz_pad).max(320.0);
    let max_card = 216.0 * t.factor;
    ((avail + gap) / (max_card + gap))
        .ceil()
        .clamp(2.0, 14.0) as usize
}

/// Computes pixel-flush 2:3 cinema poster card `(width, height)` for the current window width:
/// - `1440px` -> `6` cols (`183×272`)
/// - `1920px` -> `8` cols (`193×287`)
/// - `2048px` (`2560×1440 @ 125% DPI` maximized) -> `8` cols (`209×311`)
/// - `2560px` (`@ 100% DPI`) -> `10` cols (`215×319`)
pub fn compute_responsive_poster_card_size(viewport_w: f32, t: &ThemeTokens) -> (Pixels, Pixels) {
    let effective_vw = if viewport_w.is_finite() && viewport_w >= 400.0 {
        viewport_w
    } else {
        1440.0
    };
    let sidebar_w = (204.0 * t.factor).round();
    let horiz_pad = 2.0 * (28.0 * t.factor).round();
    let gap = (16.0 * t.factor).round();
    let avail = (effective_vw - sidebar_w - horiz_pad).max(320.0);
    let cols = compute_responsive_grid_columns(effective_vw, t) as f32;
    let card_w = ((avail - 2.0 - gap * (cols - 1.0)) / cols)
        .floor()
        .max((140.0 * t.factor).round());
    let poster_h = (card_w * 1.486).round();
    (px(card_w), px(poster_h))
}

/// Luxury artwork-first 2:3 cinema poster card (Apple TV+ x Infuse x Omni restraint):
/// - Clean full-bleed poster with subtle hairline ONLY on hover (ZERO permanent corner badge soup!)
/// - Quiet subtle bottom-right `28×28` frosted `Fragman` micro-icon button (`.stop_propagation()`)
///   so users can open the Big Trailer Hover Stage instantly without waiting for dwell (or in `ManualOnly` mode)
/// - Thin 3px bottom progress bar ONLY when actively watching
/// - Clean 2-line editorial footer: 1-line title + muted single facts line (`2024 · IMDb 8.5`)
/// - Detail-first navigation: normal poster click ALWAYS opens the full Movie/Series Detail page
///   (never auto-playing blindly, and suppressed automatically after >=6px horizontal rail drags!).
pub fn render_cinema_poster_card(
    element_id: &str,
    item: &MetaSummary,
    progress_ratio: Option<f32>,
    subtitle_override: Option<String>,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    render_cinema_poster_card_sized(
        element_id,
        item,
        progress_ratio,
        subtitle_override,
        t.s(183.0),
        t.s(272.0),
        t,
        cx,
    )
}

thread_local! {
    static POSTER_CARD_IN_LIBRARY_IDS: RefCell<Arc<HashSet<String>>> =
        RefCell::new(Arc::new(HashSet::new()));
}

/// Syncs the O(1) `Arc<HashSet<String>>` snapshot of in-library media IDs once per frame
/// before rendering browse views so every `render_cinema_poster_card*` displays an accurate
/// hover-only `+` / check `Listem` micro-button with zero signature changes or RefCell conflicts.
pub(crate) fn sync_poster_card_library_ids(ids: Arc<HashSet<String>>) {
    POSTER_CARD_IN_LIBRARY_IDS.with(|slot| {
        *slot.borrow_mut() = ids;
    });
}

fn is_poster_card_in_library(id: &str) -> bool {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return false;
    }
    POSTER_CARD_IN_LIBRARY_IDS.with(|slot| slot.borrow().contains(trimmed))
}

/// Responsive-size variant of `render_cinema_poster_card` accepting `(card_w, poster_h)` from
/// `compute_responsive_poster_card_size(app.viewport_width_px, t)` for pixel-flush grids.
#[allow(clippy::too_many_arguments)]
pub fn render_cinema_poster_card_sized(
    element_id: &str,
    item: &MetaSummary,
    progress_ratio: Option<f32>,
    subtitle_override: Option<String>,
    card_w: Pixels,
    poster_h: Pixels,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    render_cinema_poster_card_with_actions(
        element_id,
        item,
        progress_ratio,
        subtitle_override,
        is_poster_card_in_library(&item.id),
        false,
        card_w,
        poster_h,
        t,
        cx,
    )
}

/// Recommendation-rail variant of `render_cinema_poster_card_sized` that also shows a
/// hover-only top-left `icon_eye_off` ("Ilgilenmiyorum / Onerme") dismiss micro-button.
#[allow(clippy::too_many_arguments)]
pub fn render_recommendation_poster_card_sized(
    element_id: &str,
    item: &MetaSummary,
    progress_ratio: Option<f32>,
    subtitle_override: Option<String>,
    card_w: Pixels,
    poster_h: Pixels,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    render_cinema_poster_card_with_actions(
        element_id,
        item,
        progress_ratio,
        subtitle_override,
        is_poster_card_in_library(&item.id),
        true,
        card_w,
        poster_h,
        t,
        cx,
    )
}

/// Full-featured 2:3 cinema poster card with zero clutter at rest and hover-only micro-actions
/// scoped to `.group("poster-card")`:
/// - Top-right `28x28` circular `Listem` toggle (`+` / check icon)
/// - Optional top-left `28x28` circular `icon_eye_off` dismiss button (when `show_dismiss`)
/// - Bottom-right `28x28` frosted `Fragman` micro-icon button
#[allow(clippy::too_many_arguments)]
pub fn render_cinema_poster_card_with_actions(
    element_id: &str,
    item: &MetaSummary,
    progress_ratio: Option<f32>,
    subtitle_override: Option<String>,
    in_library: bool,
    show_dismiss: bool,
    card_w: Pixels,
    poster_h: Pixels,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let poster_url = item
        .poster
        .clone()
        .or_else(|| metahub_poster_url(&item.id));
    // Single Arc-shared MetaSummary replaces 3 full per-card MetaSummary clones + 6 String clones!
    let item_arc = Arc::new(item.clone());
    let hover_item = Arc::clone(&item_arc);
    let click_item = Arc::clone(&item_arc);
    let list_item = Arc::clone(&item_arc);
    let stage_item = Arc::clone(&item_arc);
    let dismiss_item = Arc::clone(&item_arc);

    let fallback_bg = t.bg_elevated;
    let fallback_fg = t.text_muted;
    let title_shared = SharedString::from(item.name.clone());
    let fallback_title = title_shared.clone();

    let active_progress = progress_ratio.filter(|&r| r > 0.02 && r < 0.96);
    let micro_bottom = if active_progress.is_some() {
        px(10.0)
    } else {
        px(8.0)
    };
    let micro_btn_id = SharedString::from(format!("{element_id}-quick-stage"));
    let list_btn_id = SharedString::from(format!("{element_id}-quick-list"));
    let dismiss_btn_id = SharedString::from(format!("{element_id}-quick-dismiss"));

    let facts_line: SharedString = if let Some(sub) = subtitle_override {
        SharedString::from(sub)
    } else {
        let year = item
            .release_info
            .as_deref()
            .and_then(|y| y.get(..4))
            .filter(|s| s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit()));
        let rating = item
            .imdb_rating
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && parse_meta_imdb(Some(s)).is_some());
        match (year, rating) {
            (Some(y), Some(r)) => SharedString::from(format!("{y} · IMDb {r}")),
            (Some(y), None) => SharedString::from(y.to_string()),
            (None, Some(r)) => SharedString::from(format!("IMDb {r}")),
            (None, None) => {
                if item.media_type.eq_ignore_ascii_case("series") {
                    SharedString::from("Dizi")
                } else {
                    SharedString::from("Film")
                }
            }
        }
    };

    div()
        .id(SharedString::from(element_id.to_string()))
        .group("poster-card")
        .flex_shrink_0()
        .w(card_w)
        .flex()
        .flex_col()
        .gap(t.s(8.0))
        .cursor_pointer()
        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
            if *hovered {
                if !this.is_rail_dragging() {
                    this.on_poster_card_hover_enter((*hover_item).clone(), cx);
                }
            } else {
                this.on_poster_card_hover_leave(hover_item.id.clone(), cx);
            }
        }))
        .on_click(cx.listener(move |this, _, _, cx| {
            if this.should_suppress_rail_click() {
                return;
            }
            this.close_hover_stage(cx);
            this.open_detail(click_item.media_type.clone(), click_item.id.clone(), cx);
        }))
        // Full-bleed 2:3 poster artwork — quiet at rest, luminous hairline on hover
        .child(
            div()
                .relative()
                .w(card_w)
                .h(poster_h)
                .rounded(t.card_radius())
                .bg(t.bg_elevated)
                .border_1()
                .border_color(rgba(0x00000000))
                .overflow_hidden()
                .shadow(t.card_shadow())
                .group_hover("poster-card", |s| s.border_color(rgba(0xffffff3d)))
                .when_some(poster_url, |el, url| {
                    el.child(
                        img(url)
                            .size_full()
                            .object_fit(ObjectFit::Cover)
                            .with_loading(move || {
                                div().size_full().bg(fallback_bg).into_any_element()
                            })
                            .with_fallback(move || {
                                div()
                                    .size_full()
                                    .bg(fallback_bg)
                                    .p(px(14.0))
                                    .flex()
                                    .items_end()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(fallback_fg)
                                    .child(fallback_title.clone())
                                    .into_any_element()
                            }),
                    )
                })
                // Hover-only top-left 28x28 dismiss ("Ilgilenmiyorum") micro-button for recommendation rails
                .when(show_dismiss, |el| {
                    let dismiss_item = Arc::clone(&dismiss_item);
                    el.child(
                        div()
                            .id(dismiss_btn_id)
                            .absolute()
                            .left(px(8.0))
                            .top(px(8.0))
                            .w(t.s(28.0))
                            .h(t.s(28.0))
                            .rounded_full()
                            .bg(rgba(0x09090cd9))
                            .border_1()
                            .border_color(rgba(0xffffff28))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .opacity(0.0)
                            .group_hover("poster-card", |s| s.opacity(1.0))
                            .hover(|s| s.bg(rgba(0x1b1d26f5)).border_color(rgba(0xffffff66)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|_, _, _, cx| {
                                    cx.stop_propagation();
                                }),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if this.should_suppress_rail_click() {
                                    return;
                                }
                                this.dismiss_recommendation(
                                    &dismiss_item.id,
                                    &dismiss_item.name,
                                    cx,
                                );
                            }))
                            .child(icon_eye_off(t.s(13.0), rgba(0xf5f5f7e0))),
                    )
                })
                // Hover-only top-right 28x28 Listem (+ / check) micro-button (zero clutter at rest!)
                .child(
                    div()
                        .id(list_btn_id)
                        .absolute()
                        .right(px(8.0))
                        .top(px(8.0))
                        .w(t.s(28.0))
                        .h(t.s(28.0))
                        .rounded_full()
                        .bg(if in_library {
                            t.cta_bg
                        } else {
                            rgba(0x09090cd9)
                        })
                        .border_1()
                        .border_color(if in_library {
                            rgba(0xffffff66)
                        } else {
                            rgba(0xffffff28)
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .opacity(0.0)
                        .group_hover("poster-card", |s| s.opacity(1.0))
                        .hover(|s| s.border_color(rgba(0xffffff80)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| {
                                cx.stop_propagation();
                            }),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if this.should_suppress_rail_click() {
                                return;
                            }
                            this.toggle_item_in_library(&list_item, cx);
                        }))
                        .child(if in_library {
                            icon_check(t.s(12.5), t.cta_text)
                        } else {
                            icon_plus(t.s(12.5), rgba(0xf5f5f7f0))
                        }),
                )
                // Quiet subtle bottom-right 28×28 frosted Fragman micro-icon button (instant Hover Stage)
                .child(
                    div()
                        .id(micro_btn_id)
                        .absolute()
                        .right(px(8.0))
                        .bottom(micro_bottom)
                        .w(t.s(28.0))
                        .h(t.s(28.0))
                        .rounded_full()
                        .bg(rgba(0x09090c66))
                        .border_1()
                        .border_color(rgba(0xffffff18))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0x111218eb)).border_color(rgba(0xffffff5c)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| {
                                cx.stop_propagation();
                            }),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if this.should_suppress_rail_click() {
                                return;
                            }
                            this.open_hover_stage_immediate((*stage_item).clone(), cx);
                        }))
                        .child(icon_film_reel(t.s(12.5), rgba(0xf5f5f7a8))),
                )
                // Subtle bottom progress bar ONLY when actively watching
                .when_some(active_progress, |el, ratio| {
                    el.child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(px(3.0))
                            .bg(rgba(0xffffff28))
                            .child(div().h_full().w(gpui::relative(ratio)).bg(t.accent)),
                    )
                }),
        )
        // Calm 2-line Apple TV+ editorial metadata footer
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .px(px(2.0))
                .child(
                    div()
                        .text_size(t.s(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text_primary)
                        .truncate()
                        .child(title_shared),
                )
                .child(
                    div()
                        .text_size(t.s(11.5))
                        .text_color(t.text_muted)
                        .truncate()
                        .child(facts_line),
                ),
        )
        .into_any_element()
}

/// Computes the inclusive-start / exclusive-end `(start, end)` card slice to mount for a
/// virtualized horizontal scroll rail, including `2` overscan cards on each side so rapid
/// panning and arrow glides stay 120Hz smooth without uploading off-screen textures.
///
/// Accepts either GPUI's native negative `offset.x` (`<= 0.0`) or positive scrolled distance (`>= 0.0`).
pub fn compute_horizontal_card_window(
    scroll_x: f32,
    viewport_w: f32,
    card_stride: f32,
    total_cards: usize,
) -> (usize, usize) {
    if total_cards == 0 {
        return (0, 0);
    }
    if !card_stride.is_finite() || card_stride <= 1.0 {
        return (0, total_cards);
    }
    const OVERSCAN: usize = 2;
    let scrolled_px = if scroll_x.is_finite() {
        scroll_x.abs()
    } else {
        0.0
    };
    let effective_vp = if viewport_w.is_finite() && viewport_w > 1.0 {
        viewport_w
    } else {
        1440.0
    };
    let first_visible = (scrolled_px / card_stride).floor().max(0.0) as usize;
    let visible_count = (effective_vp / card_stride).ceil().max(1.0) as usize;
    let start = first_visible.saturating_sub(OVERSCAN).min(total_cards);
    let end = (first_visible
        .saturating_add(visible_count)
        .saturating_add(OVERSCAN))
    .min(total_cards);
    (start, end)
}

/// Virtualized variant of [`render_horizontal_scroll_rail`] that mounts ONLY visible cards
/// plus 2 overscan cards per side, preserving pixel-exact left/right scroll spacers and
/// `<` / `>` smooth glide arrows.
#[allow(clippy::too_many_arguments)]
pub fn render_virtualized_horizontal_scroll_rail(
    rail_id: &'static str,
    total_cards: usize,
    min_overflow_items: usize,
    card_w: Pixels,
    gap: Pixels,
    arrow_top: Pixels,
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
    render_card: impl Fn(usize, &mut Context<AetherApp>) -> AnyElement,
) -> AnyElement {
    let gap_f = gap.as_f32();
    let stride = (card_w.as_f32() + gap_f).max(1.0);
    let scroll_x = app
        .rail_scroll(rail_id)
        .map(|s| s.offset().x.as_f32())
        .unwrap_or(0.0);
    let sidebar_w = (204.0 * t.factor).round();
    let horiz_pad = 2.0 * (28.0 * t.factor).round();
    let rail_vp = (app.viewport_width_px - sidebar_w - horiz_pad).max(320.0);
    let (start, end) = compute_horizontal_card_window(scroll_x, rail_vp, stride, total_cards);

    let mut children: Vec<AnyElement> = Vec::with_capacity(end.saturating_sub(start) + 2);
    if start > 0 {
        let left_spacer_w = ((start as f32) * stride - gap_f).max(0.0);
        if left_spacer_w > 0.5 {
            children.push(
                div()
                    .flex_shrink_0()
                    .w(px(left_spacer_w))
                    .h(px(1.0))
                    .into_any_element(),
            );
        }
    }
    for idx in start..end {
        children.push(render_card(idx, cx));
    }
    if end < total_cards {
        let trailing = total_cards - end;
        let right_spacer_w = ((trailing as f32) * stride - gap_f).max(0.0);
        if right_spacer_w > 0.5 {
            children.push(
                div()
                    .flex_shrink_0()
                    .w(px(right_spacer_w))
                    .h(px(1.0))
                    .into_any_element(),
            );
        }
    }

    render_horizontal_scroll_rail(
        rail_id,
        total_cards,
        min_overflow_items,
        gap,
        arrow_top,
        children,
        app,
        t,
        cx,
    )
}

/// Luxury 120fps mouse-scrollable horizontal rail container (Apple TV+ x Netflix craft):
/// - Zero-double-scroll GPUI 0.3.0 `.overflow_hidden().track_scroll(&handle)` viewport
/// - 3 effortless mouse ways to scroll:
///   1. Crisp floating 36x36px frosted circular `<` / `>` edge buttons gliding ~640px at 120fps
///   2. Direct click-and-drag mouse panning with 6px click-safe threshold + subtle inertia
///   3. Shift+Wheel and horizontal mouse wheel smooth gliding (pure vertical wheel bubbles cleanly!)
#[allow(clippy::too_many_arguments)]
pub fn render_horizontal_scroll_rail(
    rail_id: &'static str,
    item_count: usize,
    min_overflow_items: usize,
    gap: Pixels,
    arrow_top: Pixels,
    children: Vec<AnyElement>,
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> AnyElement {
    let fallback_overflow = item_count > min_overflow_items;
    let scroll_state = app.rail_scroll(rail_id);
    let can_left = scroll_state
        .map(|s| s.can_scroll_left())
        .unwrap_or(false);
    let can_right = scroll_state
        .map(|s| s.can_scroll_right(fallback_overflow))
        .unwrap_or(fallback_overflow);

    let fade_0 = t.bg_base.alpha(0.0);
    let fade_edge = t.bg_base.alpha(0.90);
    let btn_hover_bg = t.bg_surface_hover;
    let btn_hover_border = rgba(0xffffff5c);

    let mut track = div()
        .id(SharedString::from(rail_id))
        .w_full()
        .flex()
        .flex_row()
        .items_start()
        .gap(gap)
        .pb(t.s(4.0))
        .overflow_hidden()
        .on_scroll(cx.listener(move |this, ev: &ScrollEvent, _, cx| {
            if this.on_rail_wheel(rail_id, ev, cx) {
                cx.stop_propagation();
            }
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, ev: &MouseDownEvent, _, _| {
                this.begin_rail_drag(rail_id, ev.position.x);
            }),
        );

    if let Some(scroll) = scroll_state {
        track = track.track_scroll(scroll.handle());
    }

    track = track
        .children(children)
        // Subtle trailing spacer so the rightmost card glides completely clear of the right arrow
        .child(div().flex_shrink_0().w(t.s(36.0)).h(px(1.0)));

    div()
        .relative()
        .w_full()
        .child(track)
        // Soft left edge dissolve scrim + Floating Left `<` 36x36 frosted button ONLY when scrolled past start
        .when(can_left, |el| {
            el.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .w(t.s(48.0))
                    .bg(linear_gradient(
                        90.0,
                        linear_color_stop(fade_edge, 0.0),
                        linear_color_stop(fade_0, 1.0),
                    )),
            )
            .child(
                div()
                    .id(SharedString::from(format!("{rail_id}-arrow-left")))
                    .absolute()
                    .left(px(4.0))
                    .top(arrow_top)
                    .w(t.s(36.0))
                    .h(t.s(36.0))
                    .rounded_full()
                    .bg(rgba(0x111218e6))
                    .border_1()
                    .border_color(rgba(0xffffff38))
                    .shadow(t.popover_shadow())
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(btn_hover_bg).border_color(btn_hover_border))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| {
                            cx.stop_propagation();
                        }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.scroll_rail_by(rail_id, RAIL_ARROW_STEP_PX, cx);
                    }))
                    .child(icon_chevron(t.s(14.0), t.text_primary, false)),
            )
        })
        // Soft right edge dissolve scrim + Floating Right `>` 36x36 frosted button ONLY when more items exist right
        .when(can_right, |el| {
            el.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(t.s(54.0))
                    .bg(linear_gradient(
                        90.0,
                        linear_color_stop(fade_0, 0.0),
                        linear_color_stop(fade_edge, 1.0),
                    )),
            )
            .child(
                div()
                    .id(SharedString::from(format!("{rail_id}-arrow-right")))
                    .absolute()
                    .right(px(6.0))
                    .top(arrow_top)
                    .w(t.s(36.0))
                    .h(t.s(36.0))
                    .rounded_full()
                    .bg(rgba(0x111218e6))
                    .border_1()
                    .border_color(rgba(0xffffff38))
                    .shadow(t.popover_shadow())
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(btn_hover_bg).border_color(btn_hover_border))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| {
                            cx.stop_propagation();
                        }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.scroll_rail_by(rail_id, -RAIL_ARROW_STEP_PX, cx);
                    }))
                    .child(icon_chevron(t.s(14.0), t.text_primary, true)),
            )
        })
        .into_any_element()
}

// ============================================================================
// CRISP VECTOR ICONS VIA GPUI PathBuilder (ZERO UNICODE EMOJIS)
// ============================================================================

/// Crisp vector check mark rendered via GPUI `PathBuilder`.
pub fn icon_check(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut pb = PathBuilder::stroke(px(1.8));
            pb.move_to(pt(0.20, 0.52));
            pb.line_to(pt(0.42, 0.74));
            pb.line_to(pt(0.82, 0.28));
            if let Ok(path) = pb.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

/// Crisp vector plus icon rendered via GPUI `PathBuilder`.
pub fn icon_plus(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut h_bar = PathBuilder::stroke(px(1.8));
            h_bar.move_to(pt(0.20, 0.50));
            h_bar.line_to(pt(0.80, 0.50));
            if let Ok(path) = h_bar.build() {
                window.paint_path(path, color);
            }

            let mut v_bar = PathBuilder::stroke(px(1.8));
            v_bar.move_to(pt(0.50, 0.20));
            v_bar.line_to(pt(0.50, 0.80));
            if let Ok(path) = v_bar.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

/// Crisp vector close `X` icon rendered via GPUI `PathBuilder`.
pub fn icon_close(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut d1 = PathBuilder::stroke(px(1.7));
            d1.move_to(pt(0.22, 0.22));
            d1.line_to(pt(0.78, 0.78));
            if let Ok(path) = d1.build() {
                window.paint_path(path, color);
            }

            let mut d2 = PathBuilder::stroke(px(1.7));
            d2.move_to(pt(0.78, 0.22));
            d2.line_to(pt(0.22, 0.78));
            if let Ok(path) = d2.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

/// Crisp vector left/right chevron rendered via GPUI `PathBuilder`.
pub fn icon_chevron(sz: Pixels, color: Rgba, right: bool) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut pb = PathBuilder::stroke(px(1.9));
            if right {
                pb.move_to(pt(0.36, 0.20));
                pb.line_to(pt(0.68, 0.50));
                pb.line_to(pt(0.36, 0.80));
            } else {
                pb.move_to(pt(0.64, 0.20));
                pb.line_to(pt(0.32, 0.50));
                pb.line_to(pt(0.64, 0.80));
            }
            if let Ok(path) = pb.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

/// Crisp vector right-pointing arrow for Detail-first primary CTAs (`İncele` / `Sayfaya Git`).
pub fn icon_arrow_right(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut shaft = PathBuilder::stroke(px(1.8));
            shaft.move_to(pt(0.18, 0.50));
            shaft.line_to(pt(0.80, 0.50));
            if let Ok(path) = shaft.build() {
                window.paint_path(path, color);
            }

            let mut head = PathBuilder::stroke(px(1.8));
            head.move_to(pt(0.54, 0.22));
            head.line_to(pt(0.82, 0.50));
            head.line_to(pt(0.54, 0.78));
            if let Ok(path) = head.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

/// Crisp vector downward chevron for quiet dropdown triggers.
pub fn icon_chevron_down(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut pb = PathBuilder::stroke(px(1.7));
            pb.move_to(pt(0.20, 0.36));
            pb.line_to(pt(0.50, 0.66));
            pb.line_to(pt(0.80, 0.36));
            if let Ok(path) = pb.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

/// Crisp vector search magnifying glass rendered via GPUI `PathBuilder`.
pub fn icon_search_glass(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut lens = PathBuilder::stroke(px(1.6));
            lens.move_to(pt(0.43, 0.16));
            lens.curve_to(pt(0.70, 0.43), pt(0.70, 0.16));
            lens.curve_to(pt(0.43, 0.70), pt(0.70, 0.70));
            lens.curve_to(pt(0.16, 0.43), pt(0.16, 0.70));
            lens.curve_to(pt(0.43, 0.16), pt(0.16, 0.16));
            if let Ok(path) = lens.build() {
                window.paint_path(path, color);
            }

            let mut handle = PathBuilder::stroke(px(1.8));
            handle.move_to(pt(0.63, 0.63));
            handle.line_to(pt(0.86, 0.86));
            if let Ok(path) = handle.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

/// Crisp vector play triangle rendered via GPUI `PathBuilder`.
pub fn icon_play_solid(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut pb = PathBuilder::fill();
            pb.move_to(pt(0.26, 0.17));
            pb.line_to(pt(0.84, 0.50));
            pb.line_to(pt(0.26, 0.83));
            pb.close();
            if let Ok(path) = pb.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

/// Crisp vector cinema trailer / film-frame icon rendered via GPUI `PathBuilder`.
pub fn icon_film_reel(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            // Outer frame
            let mut frame = PathBuilder::stroke(px(1.5));
            frame.move_to(pt(0.14, 0.22));
            frame.line_to(pt(0.86, 0.22));
            frame.line_to(pt(0.86, 0.78));
            frame.line_to(pt(0.14, 0.78));
            frame.line_to(pt(0.14, 0.22));
            if let Ok(path) = frame.build() {
                window.paint_path(path, color);
            }

            // Inner play triangle
            let mut tri = PathBuilder::fill();
            tri.move_to(pt(0.41, 0.36));
            tri.line_to(pt(0.67, 0.50));
            tri.line_to(pt(0.41, 0.64));
            tri.close();
            if let Ok(path) = tri.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

/// Crisp vector sliders icon for compact filter controls.
pub fn icon_sliders(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            for (ny, kx) in [(0.32, 0.36), (0.68, 0.64)] {
                let mut line = PathBuilder::stroke(px(1.5));
                line.move_to(pt(0.14, ny));
                line.line_to(pt(0.86, ny));
                if let Ok(path) = line.build() {
                    window.paint_path(path, color);
                }
                let mut tick = PathBuilder::stroke(px(2.0));
                tick.move_to(pt(kx, ny - 0.13));
                tick.line_to(pt(kx, ny + 0.13));
                if let Ok(path) = tick.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

/// Crisp vector shuffle / random-pick icon rendered via GPUI `PathBuilder`.
pub fn icon_shuffle(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut p1 = PathBuilder::stroke(px(1.5));
            p1.move_to(pt(0.16, 0.30));
            p1.line_to(pt(0.38, 0.30));
            p1.line_to(pt(0.62, 0.70));
            p1.line_to(pt(0.84, 0.70));
            if let Ok(path) = p1.build() {
                window.paint_path(path, color);
            }

            let mut p2 = PathBuilder::stroke(px(1.5));
            p2.move_to(pt(0.16, 0.70));
            p2.line_to(pt(0.38, 0.70));
            p2.line_to(pt(0.62, 0.30));
            p2.line_to(pt(0.84, 0.30));
            if let Ok(path) = p2.build() {
                window.paint_path(path, color);
            }

            // Tiny arrowheads
            let mut a1 = PathBuilder::stroke(px(1.5));
            a1.move_to(pt(0.73, 0.19));
            a1.line_to(pt(0.85, 0.30));
            a1.line_to(pt(0.73, 0.41));
            if let Ok(path) = a1.build() {
                window.paint_path(path, color);
            }

            let mut a2 = PathBuilder::stroke(px(1.5));
            a2.move_to(pt(0.73, 0.59));
            a2.line_to(pt(0.85, 0.70));
            a2.line_to(pt(0.73, 0.81));
            if let Ok(path) = a2.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

/// Monochrome sidebar Home icon.
pub fn icon_nav_home(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut pb = PathBuilder::stroke(px(1.55));
            pb.move_to(pt(0.16, 0.48));
            pb.line_to(pt(0.50, 0.18));
            pb.line_to(pt(0.84, 0.48));
            pb.line_to(pt(0.84, 0.84));
            pb.line_to(pt(0.16, 0.84));
            pb.line_to(pt(0.16, 0.48));
            if let Ok(path) = pb.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

/// Monochrome sidebar Discover compass icon.
pub fn icon_nav_discover(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut ring = PathBuilder::stroke(px(1.5));
            ring.move_to(pt(0.50, 0.14));
            ring.curve_to(pt(0.86, 0.50), pt(0.86, 0.14));
            ring.curve_to(pt(0.50, 0.86), pt(0.86, 0.86));
            ring.curve_to(pt(0.14, 0.50), pt(0.14, 0.86));
            ring.curve_to(pt(0.50, 0.14), pt(0.14, 0.14));
            if let Ok(path) = ring.build() {
                window.paint_path(path, color);
            }

            let mut needle = PathBuilder::fill();
            needle.move_to(pt(0.64, 0.36));
            needle.line_to(pt(0.56, 0.56));
            needle.line_to(pt(0.36, 0.64));
            needle.line_to(pt(0.44, 0.44));
            needle.close();
            if let Ok(path) = needle.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

/// Monochrome sidebar Library bookmark icon.
pub fn icon_nav_library(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut pb = PathBuilder::stroke(px(1.55));
            pb.move_to(pt(0.24, 0.16));
            pb.line_to(pt(0.76, 0.16));
            pb.line_to(pt(0.76, 0.84));
            pb.line_to(pt(0.50, 0.66));
            pb.line_to(pt(0.24, 0.84));
            pb.line_to(pt(0.24, 0.16));
            if let Ok(path) = pb.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

/// Monochrome sidebar Addons 4-tile grid icon.
pub fn icon_nav_addons(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            for (x0, y0) in [(0.18, 0.18), (0.56, 0.18), (0.18, 0.56), (0.56, 0.56)] {
                let mut sq = PathBuilder::stroke(px(1.45));
                sq.move_to(pt(x0, y0));
                sq.line_to(pt(x0 + 0.26, y0));
                sq.line_to(pt(x0 + 0.26, y0 + 0.26));
                sq.line_to(pt(x0, y0 + 0.26));
                sq.line_to(pt(x0, y0));
                if let Ok(path) = sq.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

/// Monochrome sidebar Calendar icon (rounded frame + 2 top rings + inner header hairline).
pub fn icon_nav_calendar(color: Rgba, size: Pixels) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            // Rounded outer calendar frame
            let mut frame = PathBuilder::stroke(px(1.5));
            frame.move_to(pt(0.24, 0.24));
            frame.line_to(pt(0.76, 0.24));
            frame.curve_to(pt(0.84, 0.32), pt(0.84, 0.24));
            frame.line_to(pt(0.84, 0.76));
            frame.curve_to(pt(0.76, 0.84), pt(0.84, 0.84));
            frame.line_to(pt(0.24, 0.84));
            frame.curve_to(pt(0.16, 0.76), pt(0.16, 0.84));
            frame.line_to(pt(0.16, 0.32));
            frame.curve_to(pt(0.24, 0.24), pt(0.16, 0.24));
            if let Ok(path) = frame.build() {
                window.paint_path(path, color);
            }

            // Two top calendar binding rings
            for rx in [0.34, 0.66] {
                let mut ring = PathBuilder::stroke(px(1.55));
                ring.move_to(pt(rx, 0.14));
                ring.line_to(pt(rx, 0.29));
                if let Ok(path) = ring.build() {
                    window.paint_path(path, color);
                }
            }

            // Inner header divider hairline
            let mut bar = PathBuilder::stroke(px(1.35));
            bar.move_to(pt(0.16, 0.42));
            bar.line_to(pt(0.84, 0.42));
            if let Ok(path) = bar.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(size)
    .h(size)
    .flex_shrink_0()
    .into_any_element()
}

/// Monochrome sidebar Settings sliders/dial icon.
pub fn icon_nav_settings(sz: Pixels, color: Rgba) -> AnyElement {
    icon_sliders(sz, color)
}

/// Crisp vector speaker / mute icon for inline trailer overlays.
pub fn icon_speaker_mini(sz: Pixels, color: Rgba, muted: bool) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut cone = PathBuilder::fill();
            cone.move_to(pt(0.14, 0.38));
            cone.line_to(pt(0.32, 0.38));
            cone.line_to(pt(0.54, 0.20));
            cone.line_to(pt(0.54, 0.80));
            cone.line_to(pt(0.32, 0.62));
            cone.line_to(pt(0.14, 0.62));
            cone.close();
            if let Ok(path) = cone.build() {
                window.paint_path(path, color);
            }

            if muted {
                let mut slash1 = PathBuilder::stroke(px(1.65));
                slash1.move_to(pt(0.66, 0.36));
                slash1.line_to(pt(0.90, 0.64));
                if let Ok(path) = slash1.build() {
                    window.paint_path(path, color);
                }
                let mut slash2 = PathBuilder::stroke(px(1.65));
                slash2.move_to(pt(0.90, 0.36));
                slash2.line_to(pt(0.66, 0.64));
                if let Ok(path) = slash2.build() {
                    window.paint_path(path, color);
                }
            } else {
                let mut arc1 = PathBuilder::stroke(px(1.55));
                arc1.move_to(pt(0.65, 0.36));
                arc1.curve_to(pt(0.65, 0.64), pt(0.77, 0.50));
                if let Ok(path) = arc1.build() {
                    window.paint_path(path, color);
                }
                let mut arc2 = PathBuilder::stroke(px(1.55));
                arc2.move_to(pt(0.76, 0.24));
                arc2.curve_to(pt(0.76, 0.76), pt(0.95, 0.50));
                if let Ok(path) = arc2.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

/// Crisp vector expand/fullscreen corner-brackets icon for inline trailer handoff.
pub fn icon_fullscreen_mini(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let corners: [[(f32, f32); 3]; 4] = [
                [(0.18, 0.38), (0.18, 0.18), (0.38, 0.18)],
                [(0.62, 0.18), (0.82, 0.18), (0.82, 0.38)],
                [(0.82, 0.62), (0.82, 0.82), (0.62, 0.82)],
                [(0.38, 0.82), (0.18, 0.82), (0.18, 0.62)],
            ];
            for pts in corners {
                let mut pb = PathBuilder::stroke(px(1.65));
                pb.move_to(pt(pts[0].0, pts[0].1));
                pb.line_to(pt(pts[1].0, pts[1].1));
                pb.line_to(pt(pts[2].0, pts[2].1));
                if let Ok(path) = pb.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

/// Crisp vector slashed-eye icon for spoiler-protected user reviews.
pub fn icon_eye_off(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut upper = PathBuilder::stroke(px(1.5));
            upper.move_to(pt(0.14, 0.50));
            upper.curve_to(pt(0.86, 0.50), pt(0.50, 0.20));
            if let Ok(path) = upper.build() {
                window.paint_path(path, color);
            }

            let mut lower = PathBuilder::stroke(px(1.5));
            lower.move_to(pt(0.14, 0.50));
            lower.curve_to(pt(0.86, 0.50), pt(0.50, 0.80));
            if let Ok(path) = lower.build() {
                window.paint_path(path, color);
            }

            let mut slash = PathBuilder::stroke(px(1.65));
            slash.move_to(pt(0.20, 0.20));
            slash.line_to(pt(0.80, 0.80));
            if let Ok(path) = slash.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

/// Monochrome sidebar Downloads icon (downward arrow into tray).
pub fn icon_nav_downloads(sz: Pixels, color: Rgba) -> AnyElement {
    icon_download(sz, color)
}

/// Crisp monochrome download icon (downward arrow into tray) rendered via GPUI `PathBuilder`.
pub fn icon_download(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut shaft = PathBuilder::stroke(px(1.65));
            shaft.move_to(pt(0.50, 0.16));
            shaft.line_to(pt(0.50, 0.64));
            if let Ok(path) = shaft.build() {
                window.paint_path(path, color);
            }

            let mut head = PathBuilder::stroke(px(1.65));
            head.move_to(pt(0.30, 0.46));
            head.line_to(pt(0.50, 0.66));
            head.line_to(pt(0.70, 0.46));
            if let Ok(path) = head.build() {
                window.paint_path(path, color);
            }

            let mut tray = PathBuilder::stroke(px(1.6));
            tray.move_to(pt(0.18, 0.68));
            tray.line_to(pt(0.18, 0.82));
            tray.line_to(pt(0.82, 0.82));
            tray.line_to(pt(0.82, 0.68));
            if let Ok(path) = tray.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

/// Crisp monochrome pause icon (two vertical bars) rendered via GPUI `PathBuilder`.
pub fn icon_pause(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            for (x0, x1) in [(0.26, 0.43), (0.57, 0.74)] {
                let mut bar = PathBuilder::fill();
                bar.move_to(pt(x0, 0.18));
                bar.line_to(pt(x1, 0.18));
                bar.line_to(pt(x1, 0.82));
                bar.line_to(pt(x0, 0.82));
                bar.close();
                if let Ok(path) = bar.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

/// Crisp monochrome folder icon rendered via GPUI `PathBuilder`.
pub fn icon_folder(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            let mut pb = PathBuilder::stroke(px(1.55));
            pb.move_to(pt(0.14, 0.24));
            pb.line_to(pt(0.42, 0.24));
            pb.line_to(pt(0.50, 0.34));
            pb.line_to(pt(0.86, 0.34));
            pb.line_to(pt(0.86, 0.78));
            pb.line_to(pt(0.14, 0.78));
            pb.line_to(pt(0.14, 0.24));
            if let Ok(path) = pb.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

/// Crisp monochrome trash bin icon rendered via GPUI `PathBuilder`.
pub fn icon_trash(sz: Pixels, color: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let pt = |nx: f32, ny: f32| point(px(x + nx * w), px(y + ny * h));

            // Top lid bar
            let mut lid = PathBuilder::stroke(px(1.55));
            lid.move_to(pt(0.18, 0.26));
            lid.line_to(pt(0.82, 0.26));
            if let Ok(path) = lid.build() {
                window.paint_path(path, color);
            }

            // Lid handle
            let mut handle = PathBuilder::stroke(px(1.5));
            handle.move_to(pt(0.38, 0.26));
            handle.line_to(pt(0.38, 0.16));
            handle.line_to(pt(0.62, 0.16));
            handle.line_to(pt(0.62, 0.26));
            if let Ok(path) = handle.build() {
                window.paint_path(path, color);
            }

            // Can body
            let mut body = PathBuilder::stroke(px(1.5));
            body.move_to(pt(0.26, 0.26));
            body.line_to(pt(0.30, 0.84));
            body.line_to(pt(0.70, 0.84));
            body.line_to(pt(0.74, 0.26));
            if let Ok(path) = body.build() {
                window.paint_path(path, color);
            }

            // Inner vertical ribs
            for rx in [0.43, 0.57] {
                let mut rib = PathBuilder::stroke(px(1.35));
                rib.move_to(pt(rx, 0.40));
                rib.line_to(pt(rx, 0.72));
                if let Ok(path) = rib.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .w(sz)
    .h(sz)
    .flex_shrink_0()
    .into_any_element()
}

/// Crisp monochrome scene bookmark ribbon icon rendered via GPUI `PathBuilder`.
pub fn icon_bookmark(sz: Pixels, color: Rgba) -> AnyElement {
    icon_nav_library(sz, color)
}

#[cfg(test)]
mod tests {
    use super::{
        compute_horizontal_card_window, compute_responsive_grid_columns,
        compute_responsive_poster_card_size, format_runtime_tr, format_tr_number,
        localize_genre_tr, sanitize_synopsis_source, truncate_words,
    };
    use crate::core::config::{ThemeId, UiScale};
    use crate::ui::theme::ThemeTokens;

    #[test]
    fn truncate_words_preserves_word_boundaries() {
        let s = "Paul Atreides unites with Chani and the Fremen while seeking revenge against the conspirators who destroyed his family.";
        let out = truncate_words(s, 52);
        assert!(out.ends_with("..."));
        assert!(!out.contains("seeki"));
        assert!(out.chars().count() <= 55);
        assert_eq!(truncate_words("Short text", 40), "Short text");
    }

    #[test]
    fn sanitize_synopsis_source_fixes_mid_word_cut() {
        let raw = "Paul Atreides unites with the Fremen while on a warpath of revenge against the conspirators who destroyed his family. Facing a choice between the love of his life and the fate of the universe, he endeavors to prevent a terrible fu...";
        let cleaned = sanitize_synopsis_source(raw);
        assert!(cleaned.ends_with("terrible..."), "got: {cleaned}");
        assert!(!cleaned.contains("fu..."));
    }

    #[test]
    fn sanitize_synopsis_source_decodes_html_entities() {
        let raw = "Jun&apos;ya Enoki &amp; Aya End&#244; face &ldquo;Law & Order&rdquo; &mdash; a new threat.";
        let cleaned = sanitize_synopsis_source(raw);
        assert_eq!(
            cleaned,
            "Jun'ya Enoki & Aya Endô face \"Law & Order\" — a new threat."
        );
    }

    #[test]
    fn turkish_genre_and_runtime_localization() {
        assert_eq!(localize_genre_tr("Sci-Fi"), "Bilim Kurgu");
        assert_eq!(localize_genre_tr("Science Fiction"), "Bilim Kurgu");
        assert_eq!(localize_genre_tr("Crime"), "Suç");
        assert_eq!(localize_genre_tr("Action"), "Aksiyon");
        assert_eq!(format_runtime_tr("167 min"), "2 sa 47 dk");
        assert_eq!(format_runtime_tr("148 min"), "2 sa 28 dk");
        assert_eq!(format_runtime_tr("47 min"), "47 dk");
        assert_eq!(format_runtime_tr("40 min"), "40 dk");
        assert_eq!(format_runtime_tr("120 min"), "2 sa");
        assert_eq!(format_runtime_tr("2h 46m"), "2 sa 46 dk");
    }

    #[test]
    fn responsive_poster_grid_aligns_flush_across_monitors() {
        let t = ThemeTokens::from_config(ThemeId::Fusion, UiScale::Standard);
        for (vw, expected_cols) in [(1440.0_f32, 6usize), (1920.0, 8), (2048.0, 8), (2560.0, 10)] {
            let cols = compute_responsive_grid_columns(vw, &t);
            assert_eq!(cols, expected_cols, "vw={vw}");
            let (cw, ch) = compute_responsive_poster_card_size(vw, &t);
            let w = cw.as_f32();
            let h = ch.as_f32();
            assert!((176.0..=216.0).contains(&w), "vw={vw} card_w={w}");
            let avail = vw - 204.0 - 56.0;
            let row_total = cols as f32 * w + (cols as f32 - 1.0) * 16.0;
            assert!(row_total <= avail, "vw={vw} overflow {row_total} > {avail}");
            assert!(
                avail - row_total <= cols as f32 + 4.0,
                "vw={vw} dead gutter {}",
                avail - row_total
            );
            assert!((h / w - 1.486).abs() < 0.02, "2:3 aspect ratio vw={vw}");
        }
        // Fallback when viewport is uninitialized
        assert_eq!(compute_responsive_grid_columns(0.0, &t), 6);
    }

    #[test]
    fn turkish_number_formatting() {
        assert_eq!(format_tr_number(0), "0");
        assert_eq!(format_tr_number(999), "999");
        assert_eq!(format_tr_number(1240), "1.240");
        assert_eq!(format_tr_number(1_234_567), "1.234.567");
    }

    #[test]
    fn horizontal_card_window_virtualizes_with_overscan_and_sign_agnostics() {
        assert_eq!(compute_horizontal_card_window(0.0, 1200.0, 200.0, 0), (0, 0));
        // At start: visible 0..6, +2 overscan right -> (0, 8)
        assert_eq!(
            compute_horizontal_card_window(0.0, 1200.0, 200.0, 24),
            (0, 8)
        );
        // Mid-scroll (GPUI negative offset -1000px = 5 cards scrolled):
        // first_visible=5, visible=6 -> overscan 2 on each side => (3, 13)
        assert_eq!(
            compute_horizontal_card_window(-1000.0, 1200.0, 200.0, 24),
            (3, 13)
        );
        // Positive scroll_x produces identical window
        assert_eq!(
            compute_horizontal_card_window(1000.0, 1200.0, 200.0, 24),
            (3, 13)
        );
        // Near end: clamped cleanly to total_cards
        assert_eq!(
            compute_horizontal_card_window(-4000.0, 1200.0, 200.0, 24),
            (18, 24)
        );
        // Fewer cards than viewport -> mounts all
        assert_eq!(
            compute_horizontal_card_window(0.0, 1200.0, 200.0, 4),
            (0, 4)
        );
    }
}
