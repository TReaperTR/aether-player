use std::time::Instant;

use gpui::{point, px, Pixels, Point, ScrollEvent, ScrollHandle, Window};

/// Drag distance threshold (in logical px) before mouse press+move becomes a rail pan.
/// Movements smaller than this remain normal clicks that open the movie/series Detail page.
pub const RAIL_DRAG_THRESHOLD_PX: f32 = 6.0;

/// Smooth glide distance (in logical px) when clicking `<` or `>` horizontal rail arrows.
pub const RAIL_ARROW_STEP_PX: f32 = 640.0;

/// Vertical discrete mouse-wheel line height (3 lines/notch -> ~132px smooth glide).
pub const VERTICAL_WHEEL_LINE_HEIGHT_PX: f32 = 44.0;

/// Horizontal discrete mouse-wheel line height (Shift+Wheel / tilt wheel -> ~168px glide).
pub const HORIZONTAL_WHEEL_LINE_HEIGHT_PX: f32 = 56.0;

/// Convergence threshold (in logical px) where damped animation snaps cleanly to target
/// and stops requesting frames so idle CPU/GPU usage drops to 0%.
pub const SMOOTH_SCROLL_SNAP_EPSILON: f32 = 0.5;

/// Exponential damping constant (1/s) for silky vertical page scrolling (120/185Hz independent).
pub const VERTICAL_DAMPING_LAMBDA: f32 = 16.0;

/// Exponential damping constant (1/s) for luxurious horizontal rail gliding.
pub const HORIZONTAL_DAMPING_LAMBDA: f32 = 14.0;

/// Maximum inertia throw distance (in logical px) after releasing a mouse-drag pan.
const MAX_DRAG_INERTIA_PX: f32 = 960.0;

/// Minimum release velocity (px/s) needed to trigger subtle post-drag inertia glide.
const MIN_DRAG_INERTIA_VELOCITY: f32 = 60.0;

/// Canonical persistent horizontal rail IDs pre-registered on `AetherApp` at startup.
pub const HORIZONTAL_RAIL_IDS: &[&str] = &[
    "row-continue-watching",
    "row-top10-movies",
    "row-top10-series",
    "row-stremio-lib",
    "row-imdb-top",
    "row-new-releases",
    "row-scifi-thriller",
    "row-action-adv",
    "row-crime-drama",
    "row-animation-picks",
    "search-local-strip",
];

/// Frame-rate-independent 120fps / 185Hz critically-damped smooth scroll controller
/// wrapping GPUI 0.3.0's [`ScrollHandle`].
///
/// Follows GPUI 0.3.0's verified sign convention:
/// - `offset.x` is clamped to `[-max_offset.x, 0.0]` (`0` = far left, negative = scrolled right).
/// - `offset.y` is clamped to `[-max_offset.y, 0.0]` (`0` = top, negative = scrolled down).
///
/// Designed for GPUI's zero-double-scroll pattern:
/// `.overflow_hidden().track_scroll(state.handle()).on_scroll(...)`.
#[derive(Clone, Debug)]
pub struct SmoothScrollState {
    handle: ScrollHandle,
    current_x: f32,
    current_y: f32,
    target_x: f32,
    target_y: f32,
    animating: bool,
    last_tick: Option<Instant>,
    lambda_x: f32,
    lambda_y: f32,
    /// Optional explicit max bounds used in headless unit/integration tests without a GPUI Window.
    test_max_offset: Option<(f32, f32)>,
}

impl Default for SmoothScrollState {
    fn default() -> Self {
        Self::new()
    }
}

impl SmoothScrollState {
    /// Creates a new `SmoothScrollState` with tuned vertical (`16.0`) and horizontal (`14.0`) damping.
    pub fn new() -> Self {
        Self::with_damping(HORIZONTAL_DAMPING_LAMBDA, VERTICAL_DAMPING_LAMBDA)
    }

    /// Creates a new `SmoothScrollState` with custom horizontal/vertical damping constants (1/s).
    pub fn with_damping(lambda_x: f32, lambda_y: f32) -> Self {
        Self {
            handle: ScrollHandle::new(),
            current_x: 0.0,
            current_y: 0.0,
            target_x: 0.0,
            target_y: 0.0,
            animating: false,
            last_tick: None,
            lambda_x: lambda_x.max(1.0),
            lambda_y: lambda_y.max(1.0),
            test_max_offset: None,
        }
    }

    /// Underlying GPUI 0.3.0 [`ScrollHandle`] to pass to `.track_scroll(state.handle())`.
    #[inline]
    pub fn handle(&self) -> &ScrollHandle {
        &self.handle
    }

    /// Current rendered scroll offset (`<= 0.0` on both axes).
    #[inline]
    pub fn offset(&self) -> Point<Pixels> {
        point(px(self.current_x), px(self.current_y))
    }

    /// Current damped target scroll offset (`<= 0.0` on both axes).
    #[inline]
    pub fn target(&self) -> Point<Pixels> {
        point(px(self.target_x), px(self.target_y))
    }

    /// Non-negative maximum scroll extents (`max_offset.x >= 0`, `max_offset.y >= 0`).
    pub fn max_offset(&self) -> Point<Pixels> {
        let (mx, my, _) = self.effective_bounds();
        point(px(mx), px(my))
    }

    /// Returns `true` while an exponential damped glide is actively in progress.
    #[inline]
    pub fn is_animating(&self) -> bool {
        self.animating
    }

    /// Configures deterministic max scroll extents for headless unit/integration tests.
    pub fn set_test_max_offset(&mut self, max_x: f32, max_y: f32) {
        self.test_max_offset = Some((max_x.max(0.0), max_y.max(0.0)));
        self.clamp_state_to_bounds();
    }

    /// Handles a vertical `ScrollEvent` on a page scroller.
    /// - Precision trackpad (`Pixels`): applies 1:1 immediately with zero added latency.
    /// - Discrete mouse wheel (`Lines`): accumulates smoothly into damped `target_y`.
    /// Returns `true` if vertical scroll delta was consumed.
    pub fn on_vertical_wheel(&mut self, ev: &ScrollEvent) -> bool {
        let delta = ev.delta.pixel_delta(px(VERTICAL_WHEEL_LINE_HEIGHT_PX));
        let dy = delta.y.as_f32();
        if !dy.is_finite() || dy.abs() <= 0.01 {
            return false;
        }

        if ev.delta.precise() {
            self.sync_from_handle_if_idle();
            let (_, max_y, laid_out) = self.effective_bounds();
            let next_y = Self::clamp_axis(self.current_y + dy, max_y, laid_out);
            self.current_y = next_y;
            self.target_y = next_y;
            if (self.target_x - self.current_x).abs() < SMOOTH_SCROLL_SNAP_EPSILON {
                self.current_x = self.target_x;
                self.animating = false;
                self.last_tick = None;
            }
            self.apply_to_handle();
        } else {
            self.scroll_y_by(dy);
        }
        true
    }

    /// Handles a horizontal `ScrollEvent` on a horizontal rail (`Shift + Wheel` or `WM_MOUSEHWHEEL`
    /// or horizontal touchpad gesture).
    ///
    /// Pure vertical mouse wheel events (`delta.x == 0 && !ev.modifiers.shift`) return `false`
    /// untouched so they bubble naturally to the parent vertical page scroller!
    pub fn on_horizontal_wheel(&mut self, ev: &ScrollEvent) -> bool {
        let delta = ev.delta.pixel_delta(px(HORIZONTAL_WHEEL_LINE_HEIGHT_PX));
        let dx_raw = delta.x.as_f32();
        let dy_raw = delta.y.as_f32();
        let dx = if dx_raw.is_finite() && dx_raw.abs() > 0.01 {
            dx_raw
        } else if ev.modifiers.shift && dy_raw.is_finite() && dy_raw.abs() > 0.01 {
            dy_raw
        } else {
            return false;
        };

        if ev.delta.precise() {
            self.drag_x_by(dx);
        } else {
            self.scroll_x_by(dx);
        }
        true
    }

    /// Smoothly glides horizontally by `delta_x` (negative = right `>`, positive = left `<`).
    pub fn scroll_x_by(&mut self, delta_x: f32) {
        if !delta_x.is_finite() || delta_x.abs() <= 0.01 {
            return;
        }
        self.sync_from_handle_if_idle();
        let (max_x, _, laid_out) = self.effective_bounds();
        let next_target = Self::clamp_axis(self.target_x + delta_x, max_x, laid_out);
        self.target_x = next_target;
        self.maybe_start_animation();
    }

    /// Smoothly glides vertically by `delta_y` (negative = down, positive = up).
    pub fn scroll_y_by(&mut self, delta_y: f32) {
        if !delta_y.is_finite() || delta_y.abs() <= 0.01 {
            return;
        }
        self.sync_from_handle_if_idle();
        let (_, max_y, laid_out) = self.effective_bounds();
        let next_target = Self::clamp_axis(self.target_y + delta_y, max_y, laid_out);
        self.target_y = next_target;
        self.maybe_start_animation();
    }

    /// Smoothly glides horizontally to an explicit target offset (`<= 0.0`).
    pub fn scroll_to_x(&mut self, target_x: f32) {
        self.sync_from_handle_if_idle();
        let (max_x, _, laid_out) = self.effective_bounds();
        self.target_x = Self::clamp_axis(target_x, max_x, laid_out);
        self.maybe_start_animation();
    }

    /// Smoothly glides vertically to an explicit target offset (`<= 0.0`).
    pub fn scroll_to_y(&mut self, target_y: f32) {
        self.sync_from_handle_if_idle();
        let (_, max_y, laid_out) = self.effective_bounds();
        self.target_y = Self::clamp_axis(target_y, max_y, laid_out);
        self.maybe_start_animation();
    }

    /// Sets the scroll offset immediately without animation (e.g. startup positioning or reset).
    pub fn set_immediate_offset(&mut self, x: f32, y: f32) {
        let (max_x, max_y, laid_out) = self.effective_bounds();
        let cx = Self::clamp_axis(x, max_x, laid_out);
        let cy = Self::clamp_axis(y, max_y, laid_out);
        self.current_x = cx;
        self.current_y = cy;
        self.target_x = cx;
        self.target_y = cy;
        self.animating = false;
        self.last_tick = None;
        self.apply_to_handle();
    }

    /// Direct 1:1 horizontal pan during active mouse-drag (or precision trackpad swipe).
    pub fn drag_x_by(&mut self, delta_x: f32) {
        if !delta_x.is_finite() {
            return;
        }
        self.sync_from_handle_if_idle();
        let (max_x, _, laid_out) = self.effective_bounds();
        let next_x = Self::clamp_axis(self.current_x + delta_x, max_x, laid_out);
        self.current_x = next_x;
        self.target_x = next_x;
        if (self.target_y - self.current_y).abs() < SMOOTH_SCROLL_SNAP_EPSILON {
            self.current_y = self.target_y;
            self.animating = false;
            self.last_tick = None;
        }
        self.apply_to_handle();
    }

    /// Releases a mouse drag with subtle critically-damped inertia momentum.
    pub fn release_drag_inertia_x(&mut self, velocity_px_per_sec: f32) {
        if !velocity_px_per_sec.is_finite()
            || velocity_px_per_sec.abs() < MIN_DRAG_INERTIA_VELOCITY
        {
            return;
        }
        let throw_px = (velocity_px_per_sec * 0.14).clamp(-MAX_DRAG_INERTIA_PX, MAX_DRAG_INERTIA_PX);
        self.scroll_x_by(throw_px);
    }

    /// Returns `true` when the rail is scrolled right of its left origin (`offset.x < -2px`).
    pub fn can_scroll_left(&self) -> bool {
        let live_x = if self.animating || self.test_max_offset.is_some() {
            self.current_x.min(self.target_x)
        } else {
            self.handle.offset().x.as_f32().min(self.current_x)
        };
        live_x < -2.0
    }

    /// Returns `true` when more content exists to the right of the viewport.
    /// Before GPUI's first prepaint pass populates `bounds`, uses `fallback_has_overflow`
    /// so right scroll arrows render immediately on frame 1 without layout flash.
    pub fn can_scroll_right(&self, fallback_has_overflow: bool) -> bool {
        let (max_x, _, laid_out) = self.effective_bounds();
        if !laid_out {
            return fallback_has_overflow;
        }
        if max_x <= 2.0 {
            return false;
        }
        let live_x = if self.animating || self.test_max_offset.is_some() {
            self.current_x.min(self.target_x)
        } else {
            self.handle.offset().x.as_f32()
        };
        live_x > -(max_x - 2.0)
    }

    /// Returns `true` when vertical scroll is within `threshold_px` of the bottom edge.
    /// Used to auto-expand paginated 839-item library grids seamlessly on scroll.
    pub fn near_bottom(&self, threshold_px: f32) -> bool {
        let (_, max_y, laid_out) = self.effective_bounds();
        if !laid_out || max_y <= 10.0 {
            return false;
        }
        let deepest_y = if self.animating || self.test_max_offset.is_some() {
            self.current_y.min(self.target_y)
        } else {
            self.handle.offset().y.as_f32().min(self.current_y)
        };
        let remaining = (max_y + deepest_y).max(0.0);
        remaining <= threshold_px.max(0.0)
    }

    /// Immediately resets scroll position to `(0, 0)` and halts any running glide.
    pub fn reset(&mut self) {
        self.current_x = 0.0;
        self.current_y = 0.0;
        self.target_x = 0.0;
        self.target_y = 0.0;
        self.animating = false;
        self.last_tick = None;
        self.apply_to_handle();
    }

    /// Advances smooth damping during `Render::render` using real elapsed frame delta.
    /// Returns `true` ONLY while still animating so callers invoke
    /// `window.request_animation_frame()` with 0% idle CPU when settled!
    pub fn step(&mut self, _window: &Window) -> bool {
        if !self.animating {
            return false;
        }
        let now = Instant::now();
        let dt = self
            .last_tick
            .map(|prev| now.duration_since(prev).as_secs_f32())
            .unwrap_or(1.0 / 120.0)
            .clamp(0.001, 0.05);
        self.last_tick = Some(now);
        self.step_dt(dt)
    }

    /// Deterministic exponential damping step for a given `dt_secs`.
    /// Snaps cleanly to target and sets `animating = false` once both axes are `< 0.5px`.
    pub fn step_dt(&mut self, dt_secs: f32) -> bool {
        if !self.animating {
            return false;
        }
        let dt = dt_secs.clamp(0.0005, 0.05);
        self.clamp_state_to_bounds();

        let alpha_x = 1.0 - (-self.lambda_x * dt).exp();
        let alpha_y = 1.0 - (-self.lambda_y * dt).exp();

        self.current_x += (self.target_x - self.current_x) * alpha_x;
        self.current_y += (self.target_y - self.current_y) * alpha_y;

        let mut still_moving = false;
        if (self.target_x - self.current_x).abs() < SMOOTH_SCROLL_SNAP_EPSILON {
            self.current_x = self.target_x;
        } else {
            still_moving = true;
        }

        if (self.target_y - self.current_y).abs() < SMOOTH_SCROLL_SNAP_EPSILON {
            self.current_y = self.target_y;
        } else {
            still_moving = true;
        }

        self.animating = still_moving;
        if !still_moving {
            self.last_tick = None;
        }
        self.apply_to_handle();
        still_moving
    }

    fn effective_bounds(&self) -> (f32, f32, bool) {
        if let Some((mx, my)) = self.test_max_offset {
            return (mx, my, true);
        }
        let max = self.handle.max_offset();
        let bounds = self.handle.bounds();
        let laid_out = bounds.size.width > px(0.0) || bounds.size.height > px(0.0);
        (max.x.as_f32().max(0.0), max.y.as_f32().max(0.0), laid_out)
    }

    fn clamp_axis(val: f32, max_pos: f32, laid_out: bool) -> f32 {
        if !val.is_finite() {
            return 0.0;
        }
        if max_pos > 0.0 {
            val.clamp(-max_pos, 0.0)
        } else if laid_out {
            0.0
        } else {
            val.min(0.0)
        }
    }

    fn clamp_state_to_bounds(&mut self) {
        let (max_x, max_y, laid_out) = self.effective_bounds();
        self.target_x = Self::clamp_axis(self.target_x, max_x, laid_out);
        self.target_y = Self::clamp_axis(self.target_y, max_y, laid_out);
        self.current_x = Self::clamp_axis(self.current_x, max_x, laid_out);
        self.current_y = Self::clamp_axis(self.current_y, max_y, laid_out);
    }

    fn sync_from_handle_if_idle(&mut self) {
        if self.animating || self.test_max_offset.is_some() {
            return;
        }
        let cur = self.handle.offset();
        self.current_x = cur.x.as_f32();
        self.current_y = cur.y.as_f32();
        self.target_x = self.current_x;
        self.target_y = self.current_y;
    }

    fn maybe_start_animation(&mut self) {
        let dx = (self.target_x - self.current_x).abs();
        let dy = (self.target_y - self.current_y).abs();
        if dx >= SMOOTH_SCROLL_SNAP_EPSILON || dy >= SMOOTH_SCROLL_SNAP_EPSILON {
            if !self.animating {
                self.last_tick = None;
            }
            self.animating = true;
        } else {
            self.current_x = self.target_x;
            self.current_y = self.target_y;
            self.animating = false;
            self.last_tick = None;
            self.apply_to_handle();
        }
    }

    fn apply_to_handle(&self) {
        self.handle
            .set_offset(point(px(self.current_x), px(self.current_y)));
    }
}

/// Tracks active left-button horizontal click-and-drag panning on a rail with a 6px click-safe
/// threshold and exponential-moving-average release velocity for subtle inertia glide.
#[derive(Clone, Debug)]
pub struct RailDragState {
    pub rail_id: String,
    pub start_x: Pixels,
    pub last_x: Pixels,
    pub last_time: Instant,
    pub velocity_x: f32,
    pub dragged: bool,
}

impl RailDragState {
    /// Starts tracking a potential drag gesture on `rail_id` at pointer `x`.
    pub fn begin(rail_id: impl Into<String>, x: Pixels) -> Self {
        Self {
            rail_id: rail_id.into(),
            start_x: x,
            last_x: x,
            last_time: Instant::now(),
            velocity_x: 0.0,
            dragged: false,
        }
    }

    /// Processes a pointer move to `x`.
    /// Returns `Some(step_dx)` once total movement crosses [`RAIL_DRAG_THRESHOLD_PX`],
    /// leaving sub-6px jitters untouched so normal clicks open the movie/series Detail page.
    pub fn update(&mut self, x: Pixels) -> Option<f32> {
        let now = Instant::now();
        if !self.dragged {
            let total_dx = (x - self.start_x).as_f32();
            if total_dx.abs() < RAIL_DRAG_THRESHOLD_PX {
                return None;
            }
            self.dragged = true;
            let dt = now
                .duration_since(self.last_time)
                .as_secs_f32()
                .clamp(0.004, 0.1);
            self.velocity_x = total_dx / dt;
            self.last_x = x;
            self.last_time = now;
            return Some(total_dx);
        }

        let step_dx = (x - self.last_x).as_f32();
        let dt = now
            .duration_since(self.last_time)
            .as_secs_f32()
            .clamp(0.002, 0.1);
        let inst_v = step_dx / dt;
        self.velocity_x = self.velocity_x * 0.65 + inst_v * 0.35;
        self.last_x = x;
        self.last_time = now;
        Some(step_dx)
    }

    /// Finalizes the drag gesture on mouse-up, returning release velocity (px/s) if a real drag
    /// occurred and pointer motion was recent enough for inertia.
    pub fn finish(self) -> Option<f32> {
        if !self.dragged {
            return None;
        }
        if self.last_time.elapsed().as_millis() <= 90
            && self.velocity_x.abs() >= MIN_DRAG_INERTIA_VELOCITY
        {
            Some(self.velocity_x)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smooth_scroll_converges_and_halts_below_half_pixel() {
        let mut sc = SmoothScrollState::new();
        sc.set_test_max_offset(1800.0, 2400.0);

        sc.scroll_y_by(-300.0);
        assert!(sc.is_animating());
        assert_eq!(sc.target().y, px(-300.0));

        let mut steps = 0;
        while sc.step_dt(1.0 / 120.0) && steps < 240 {
            steps += 1;
        }
        assert!(!sc.is_animating(), "animation must settle cleanly");
        assert!(steps > 5 && steps < 120, "unexpected step count: {steps}");
        assert_eq!(sc.offset().y, px(-300.0));
        assert_eq!(sc.handle().offset().y, px(-300.0));
    }

    #[test]
    fn smooth_scroll_clamps_negative_and_positive_bounds() {
        let mut sc = SmoothScrollState::new();
        sc.set_test_max_offset(1200.0, 800.0);

        // Over-scrolling right (> button) clamps cleanly to -max_x
        sc.scroll_x_by(-2000.0);
        assert_eq!(sc.target().x, px(-1200.0));
        while sc.step_dt(1.0 / 120.0) {}
        assert_eq!(sc.offset().x, px(-1200.0));
        assert!(sc.can_scroll_left());
        assert!(!sc.can_scroll_right(true));

        // Over-scrolling left (< button) clamps cleanly to 0.0
        sc.scroll_x_by(3000.0);
        assert_eq!(sc.target().x, px(0.0));
        while sc.step_dt(1.0 / 120.0) {}
        assert_eq!(sc.offset().x, px(0.0));
        assert!(!sc.can_scroll_left());
        assert!(sc.can_scroll_right(false));

        // Vertical near_bottom check
        assert!(!sc.near_bottom(200.0));
        sc.set_immediate_offset(0.0, -650.0);
        assert!(sc.near_bottom(200.0));
    }

    #[test]
    fn smooth_scroll_drag_inertia_and_reset() {
        let mut sc = SmoothScrollState::new();
        sc.set_test_max_offset(2000.0, 1000.0);

        sc.drag_x_by(-220.0);
        assert!(!sc.is_animating());
        assert_eq!(sc.offset().x, px(-220.0));

        sc.release_drag_inertia_x(-1200.0);
        assert!(sc.is_animating());
        assert!(sc.target().x < px(-220.0));
        while sc.step_dt(1.0 / 120.0) {}
        assert!(!sc.is_animating());
        assert_eq!(sc.offset().x, sc.target().x);

        sc.reset();
        assert!(!sc.is_animating());
        assert_eq!(sc.offset().x, px(0.0));
        assert_eq!(sc.offset().y, px(0.0));
    }

    #[test]
    fn rail_drag_threshold_preserves_normal_clicks() {
        let mut drag = RailDragState::begin("row-top10-movies", px(500.0));
        assert_eq!(drag.update(px(503.5)), None);
        assert!(!drag.dragged);
        assert_eq!(drag.update(px(497.0)), None);
        assert!(!drag.dragged);

        // Crossing >= 6px activates drag cleanly
        let step = drag.update(px(490.0));
        assert!(step.is_some());
        assert!(drag.dragged);
        assert!((step.unwrap() - (-10.0)).abs() < 0.01);
    }
}
