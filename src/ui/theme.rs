use gpui::{px, rgb, rgba, BoxShadow, Hsla, Pixels, Point, Rgba};

use crate::core::config::{ThemeId, UiScale};
use crate::core::library::WatchStatus;

/// Luxury OLED design tokens for AetherPlayer GPUI across all 5 live-switchable themes
/// and 4 responsive UI scale factors (`Compact` / `Standard` / `Large` / `4K TV`).
#[derive(Debug, Clone, Copy)]
pub struct ThemeTokens {
    pub id: ThemeId,
    pub scale: UiScale,
    pub factor: f32,

    // Core OLED & elevated surfaces
    pub bg_base: Rgba,
    pub bg_sidebar: Rgba,
    pub bg_topbar: Rgba,
    pub bg_elevated: Rgba,
    pub bg_surface: Rgba,
    pub bg_surface_hover: Rgba,
    pub bg_glass: Rgba,
    pub bg_popover: Rgba,
    pub bg_sheet: Rgba,
    pub bg_control: Rgba,
    pub bg_control_hover: Rgba,
    pub bg_scrim: Rgba,

    // Hairline borders
    pub border_hairline: Rgba,
    pub border_subtle: Rgba,
    pub border_strong: Rgba,
    pub border_focus: Rgba,

    // Typography ink hierarchy
    pub text_primary: Rgba,
    pub text_secondary: Rgba,
    pub text_muted: Rgba,

    // Restraint Rule: Pure-white primary CTAs
    pub cta_bg: Rgba,
    pub cta_bg_hover: Rgba,
    pub cta_text: Rgba,

    // Restrained playback & progress accent (never splashed everywhere)
    pub accent: Rgba,
    pub accent_soft: Rgba,

    // Calm semantic status tokens (never neon rainbow)
    pub status_ok: Rgba,
    pub status_ok_bg: Rgba,
    pub status_warn: Rgba,
    pub status_warn_bg: Rgba,
    pub status_err: Rgba,
    pub status_err_bg: Rgba,
    pub status_info: Rgba,
    pub status_info_bg: Rgba,

    // Theme-character corner radii (unscaled base px)
    pub radius_card: f32,
    pub radius_panel: f32,
    pub radius_button: f32,
    pub radius_pill: f32,
}

impl ThemeTokens {
    pub fn from_config(id: ThemeId, scale: UiScale) -> Self {
        let factor = scale.factor();
        let (
            bg_base,
            bg_sidebar,
            bg_topbar,
            bg_elevated,
            bg_surface,
            bg_surface_hover,
            bg_glass,
            bg_popover,
            bg_sheet,
            border_hairline,
            border_subtle,
            border_strong,
            cta_text,
            accent,
            accent_soft,
            radius_card,
            radius_panel,
            radius_button,
            radius_pill,
        ) = match id {
            // 1. Cinema Fusion: OLED obsidian base, elevated slate, pure white CTA, restrained crimson progress
            ThemeId::Fusion => (
                rgb(0x09090c),
                rgb(0x0b0b0f),
                rgba(0x09090cec),
                rgb(0x121319),
                rgb(0x181a22),
                rgb(0x222530),
                rgba(0x15171feb),
                rgba(0x111218fa),
                rgba(0x101116fa),
                rgba(0xffffff0f),
                rgba(0xffffff16),
                rgba(0xffffff26),
                rgb(0x09090c),
                rgb(0xe50914),
                rgba(0xe5091426),
                12.0,
                16.0,
                8.0,
                999.0,
            ),
            // 2. Netflix Obsidian: crisp carbon black, sharp 6px radii, crimson playback accent
            ThemeId::Netflix => (
                rgb(0x0a0a0a),
                rgb(0x0d0d0d),
                rgba(0x0a0a0aed),
                rgb(0x141414),
                rgb(0x1c1c1c),
                rgb(0x262626),
                rgba(0x161616ee),
                rgba(0x131313fa),
                rgba(0x111111fa),
                rgba(0xffffff0f),
                rgba(0xffffff16),
                rgba(0xffffff28),
                rgb(0x0a0a0a),
                rgb(0xe50914),
                rgba(0xe5091428),
                6.0,
                8.0,
                6.0,
                6.0,
            ),
            // 3. Prime Sapphire: deep midnight navy base, sapphire accent
            ThemeId::Prime => (
                rgb(0x060b12),
                rgb(0x080e18),
                rgba(0x060b12ea),
                rgb(0x0f1826),
                rgb(0x152236),
                rgb(0x1d2e47),
                rgba(0x0f1928eb),
                rgba(0x0c1421fa),
                rgba(0x0a111cfa),
                rgba(0xe2f1ff10),
                rgba(0xe2f1ff18),
                rgba(0xe2f1ff2c),
                rgb(0x060b12),
                rgb(0x00a8e1),
                rgba(0x00a8e128),
                10.0,
                14.0,
                8.0,
                999.0,
            ),
            // 4. Apple Liquid: soft frosted neutral surfaces, Apple blue accent, generous radii
            ThemeId::AppleGlass => (
                rgb(0x0c0c10),
                rgb(0x111117),
                rgba(0x101016e6),
                rgb(0x181821),
                rgb(0x21212c),
                rgb(0x2b2b39),
                rgba(0x1f1f2bee),
                rgba(0x181822f8),
                rgba(0x15151ef8),
                rgba(0xffffff12),
                rgba(0xffffff1c),
                rgba(0xffffff30),
                rgb(0x0c0c10),
                rgb(0x0a84ff),
                rgba(0x0a84ff28),
                14.0,
                18.0,
                10.0,
                999.0,
            ),
            // 5. AMOLED Pure: true #000000 black, warm cinema gold accent
            ThemeId::Amoled => (
                rgb(0x000000),
                rgb(0x030304),
                rgba(0x000000f0),
                rgb(0x0b0b0e),
                rgb(0x121216),
                rgb(0x1b1b21),
                rgba(0x0d0d10f2),
                rgba(0x0a0a0dfa),
                rgba(0x08080bfa),
                rgba(0xffffff10),
                rgba(0xffffff18),
                rgba(0xffffff2a),
                rgb(0x000000),
                rgb(0xf5b841),
                rgba(0xf5b84126),
                12.0,
                16.0,
                8.0,
                999.0,
            ),
        };

        Self {
            id,
            scale,
            factor,
            bg_base,
            bg_sidebar,
            bg_topbar,
            bg_elevated,
            bg_surface,
            bg_surface_hover,
            bg_glass,
            bg_popover,
            bg_sheet,
            bg_control: rgba(0xffffff09),
            bg_control_hover: rgba(0xffffff14),
            bg_scrim: rgba(0x000000b8),
            border_hairline,
            border_subtle,
            border_strong,
            border_focus: rgba(0xf5f5f766),
            text_primary: rgb(0xf5f5f7),
            text_secondary: rgb(0xa1a1aa),
            text_muted: rgb(0x71717a),
            cta_bg: rgb(0xf5f5f7),
            cta_bg_hover: rgb(0xffffff),
            cta_text,
            accent,
            accent_soft,
            status_ok: rgb(0x4ade80),
            status_ok_bg: rgba(0x4ade801e),
            status_warn: rgb(0xf5b841),
            status_warn_bg: rgba(0xf5b8411f),
            status_err: rgb(0xf87171),
            status_err_bg: rgba(0xf871711f),
            status_info: rgb(0x60a5fa),
            status_info_bg: rgba(0x60a5fa1f),
            radius_card,
            radius_panel,
            radius_button,
            radius_pill,
        }
    }

    /// Scales a base pixel measurement by the active `UiScale` factor.
    #[inline]
    pub fn s(&self, base_px: f32) -> Pixels {
        px((base_px * self.factor).round())
    }

    #[inline]
    pub fn card_radius(&self) -> Pixels {
        px(self.radius_card)
    }

    #[inline]
    pub fn panel_radius(&self) -> Pixels {
        px(self.radius_panel)
    }

    #[inline]
    pub fn button_radius(&self) -> Pixels {
        px(self.radius_button)
    }

    #[inline]
    pub fn pill_radius(&self) -> Pixels {
        px(self.radius_pill)
    }

    /// Subtle cinema card elevation shadow.
    pub fn card_shadow(&self) -> Vec<BoxShadow> {
        vec![BoxShadow {
            color: Hsla::from(rgba(0x00000066)),
            offset: Point {
                x: px(0.0),
                y: px(10.0),
            },
            blur_radius: px(24.0),
            spread_radius: px(-4.0),
            inset: false,
        }]
    }

    /// Crisp elevated shadow for Zed/Apple floating dropdown popovers.
    pub fn popover_shadow(&self) -> Vec<BoxShadow> {
        vec![BoxShadow {
            color: Hsla::from(rgba(0x000000b8)),
            offset: Point {
                x: px(0.0),
                y: px(14.0),
            },
            blur_radius: px(34.0),
            spread_radius: px(-4.0),
            inset: false,
        }]
    }

    /// Floating panel / sheet / modal shadow (Quick-Preview Sheet, Command Palette, Subtitle Studio).
    pub fn modal_shadow(&self) -> Vec<BoxShadow> {
        vec![BoxShadow {
            color: Hsla::from(rgba(0x000000bd)),
            offset: Point {
                x: px(0.0),
                y: px(20.0),
            },
            blur_radius: px(48.0),
            spread_radius: px(-2.0),
            inset: false,
        }]
    }

    /// Subtle watch-status indicator dot color.
    pub fn watch_status_color(&self, status: WatchStatus) -> Rgba {
        match status {
            WatchStatus::Watching => self.status_ok,
            WatchStatus::Completed => self.status_info,
            WatchStatus::Planned => self.status_warn,
            WatchStatus::Dropped => self.status_err,
        }
    }

    /// Swatch preview metadata for Settings theme cards.
    pub fn swatch_meta(id: ThemeId) -> (&'static str, &'static str, Rgba, Rgba, Rgba) {
        match id {
            ThemeId::Fusion => (
                "Cinema Fusion",
                "OLED derin siyah, yumuşak cam yüzeyler",
                rgb(0x09090c),
                rgb(0x13141a),
                rgb(0xe50914),
            ),
            ThemeId::Netflix => (
                "Netflix Obsidian",
                "Keskin 6px köşeler, saf karbon kontrast",
                rgb(0x0a0a0a),
                rgb(0x1c1c1c),
                rgb(0xe50914),
            ),
            ThemeId::Prime => (
                "Prime Sapphire",
                "Gece laciverti yüzeyler, safir vurgu",
                rgb(0x060b12),
                rgb(0x152236),
                rgb(0x00a8e1),
            ),
            ThemeId::AppleGlass => (
                "Apple Liquid",
                "Yükseltilmiş buzlu nötr katmanlar, mavi vurgu",
                rgb(0x0c0c10),
                rgb(0x21212c),
                rgb(0x0a84ff),
            ),
            ThemeId::Amoled => (
                "AMOLED Pure",
                "Gerçek #000000 siyah, sıcak sinema altını",
                rgb(0x000000),
                rgb(0x121216),
                rgb(0xf5b841),
            ),
        }
    }
}
