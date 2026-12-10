#![allow(dead_code)]

use std::{
    collections::HashMap,
    hash::Hash,
    sync::atomic::{AtomicBool, Ordering},
};

use iced::time::Instant;

mod widgets;

#[allow(unused_imports)]
pub(in crate::app) use widgets::{
    BreathingDot, ClippedWidth, Collapse, DraftDockConfig, DraftDockStage, Inert, Reveal,
    TabIndicator, breathing_dot, clipped_width, collapse, draft_dock_stage, inert, modal_opacity,
    modal_reveal, popover_opacity, popover_reveal, reveal, tab_indicator,
};

/// Upper bound on a single frame delta so animations always advance on real wall-clock
/// time even during slow debug frames, while guarding against multi-second process sleep.
pub(in crate::app) const MAX_FRAME_DT: f32 = 0.50;
/// Initial step applied on the first frame so interactions respond immediately with zero
/// ease-in lag while preserving smooth multi-frame progression on 60Hz displays.
pub(in crate::app) const FIRST_FRAME_DT: f32 = 1.0 / 120.0;
const DEFAULT_REST_DELTA: f32 = 0.008;
const EXIT_DURATION_SCALE: f32 = 0.68;
const MOUNT_EPSILON: f32 = 0.008;
const REMAINING_SNAP_SECS: f32 = 0.004;
const LIGHT_BACKDROP_MAX_ALPHA: f32 = 0.26;
const DARK_BACKDROP_MAX_ALPHA: f32 = 0.52;

/// Normalized truncated cubic ease-out (`u = 0.85 * t`) so motion starts instantly at high
/// velocity (zero ease-in lag) and settles cleanly at `t = 1.0` without an invisible tail.
const EASE_OUT_SPAN: f32 = 0.85;
const EASE_OUT_NORM: f32 =
    1.0 - (1.0 - EASE_OUT_SPAN) * (1.0 - EASE_OUT_SPAN) * (1.0 - EASE_OUT_SPAN);

static ENABLED: AtomicBool = AtomicBool::new(true);

#[cfg(test)]
std::thread_local! {
    static TEST_ENABLED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Evaluates the instant-start cubic ease-out curve for normalized time `t` in `[0.0, 1.0]`.
pub(in crate::app) fn ease_out(t: f32) -> f32 {
    if !t.is_finite() || t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    let inv = 1.0 - t * EASE_OUT_SPAN;
    ((1.0 - inv * inv * inv) / EASE_OUT_NORM).clamp(0.0, 1.0)
}

/// Returns whether desktop motion is currently enabled.
///
/// Under `#[cfg(test)]`, defaults to `false` (instant settle) on each thread so
/// headless interaction tests observe deterministic layout without advancing
/// animation frames. Dedicated motion tests can opt in via [`with_enabled_for_test`].
pub(in crate::app) fn is_enabled() -> bool {
    #[cfg(test)]
    {
        TEST_ENABLED.with(|cell| cell.get().unwrap_or(false))
    }
    #[cfg(not(test))]
    {
        ENABLED.load(Ordering::Relaxed)
    }
}

/// Enables or disables desktop motion.
///
/// Built-in `shadcn-iced` widget transitions (150ms `ease-in-out` button hover/press
/// fades and 100ms 0.95-scale anchored popups) are intentionally kept disabled so
/// native buttons, tabs, selects, and menus react instantaneously without laggy tails.
pub(in crate::app) fn set_enabled(enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
    shadcn_iced::animation::set_enabled(false);
}

/// Reads the OS reduced-motion setting and synchronizes desktop motion.
///
/// On Windows this queries `SPI_GETCLIENTAREAANIMATION`; when the user disables
/// client-area animations in Windows Accessibility settings, motion snaps instantly.
pub(in crate::app) fn sync_system_preference() -> bool {
    #[cfg(all(windows, not(test)))]
    {
        use windows::Win32::UI::WindowsAndMessaging::{
            SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
        };

        let mut client_area_animation: i32 = 1;
        // SAFETY: `SystemParametersInfoW` writes a 4-byte `BOOL` into `client_area_animation`.
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some((&raw mut client_area_animation).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        }
        .is_ok();
        if ok {
            let enabled = client_area_animation != 0;
            set_enabled(enabled);
            return enabled;
        }
        set_enabled(is_enabled());
        is_enabled()
    }
    #[cfg(not(all(windows, not(test))))]
    {
        shadcn_iced::animation::set_enabled(false);
        is_enabled()
    }
}

/// Computes the modal scrim opacity for a normalized visibility `progress` (`[0.0, 1.0]`).
pub(in crate::app) fn backdrop_alpha(progress: f32, dark: bool) -> f32 {
    let max_alpha = if dark {
        DARK_BACKDROP_MAX_ALPHA
    } else {
        LIGHT_BACKDROP_MAX_ALPHA
    };
    progress.clamp(0.0, 1.0) * max_alpha
}

#[cfg(test)]
pub(in crate::app) fn with_enabled_for_test<R>(enabled: bool, run: impl FnOnce() -> R) -> R {
    struct Reset(Option<bool>);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_ENABLED.with(|cell| cell.set(self.0));
        }
    }

    let previous = TEST_ENABLED.with(|cell| {
        let prev = cell.get();
        cell.set(Some(enabled));
        prev
    });
    let _guard = Reset(previous);
    run()
}

/// Linear interpolation from `from` to `to` by factor `t`.
pub(in crate::app) fn lerp(from: f32, to: f32, t: f32) -> f32 {
    from + (to - from) * t
}

/// Timing parameters for deterministic wall-clock instant-start ease-out transitions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) struct SpringParams {
    pub duration_secs: f32,
    pub exit_duration_secs: f32,
    pub rest_delta: f32,
}

impl SpringParams {
    /// Crisp micro-interactions (tab indicator, hover rails, floating pills): 90ms enter / 70ms exit.
    pub const MICRO: Self = Self::with_exit_ms(90.0, 70.0);

    /// Responsive disclosures, search bars, suggestion popovers, and command palette: 110ms enter / 85ms exit.
    pub const SNAPPY: Self = Self::with_exit_ms(110.0, 85.0);

    /// Zero-overshoot workspace layout transitions (sidebar, right panel, details, terminal): 140ms enter / 110ms exit.
    pub const SMOOTH: Self = Self::with_exit_ms(140.0, 110.0);

    /// Clean, decisive modal overlay transitions (settings, usage, gallery): 130ms enter / 100ms exit.
    pub const GENTLE: Self = Self::with_exit_ms(130.0, 100.0);

    /// Creates timing parameters from enter duration in milliseconds (exit defaults to ~68%).
    pub const fn from_ms(duration_ms: f32) -> Self {
        let secs = duration_ms / 1000.0;
        Self {
            duration_secs: secs,
            exit_duration_secs: secs * EXIT_DURATION_SCALE,
            rest_delta: DEFAULT_REST_DELTA,
        }
    }

    /// Creates timing parameters with explicit enter and exit durations in milliseconds.
    pub const fn with_exit_ms(enter_ms: f32, exit_ms: f32) -> Self {
        Self {
            duration_secs: enter_ms / 1000.0,
            exit_duration_secs: exit_ms / 1000.0,
            rest_delta: DEFAULT_REST_DELTA,
        }
    }

    pub const fn with_precision(mut self, rest_delta: f32, _rest_velocity: f32) -> Self {
        self.rest_delta = rest_delta;
        self
    }

    /// Scales transition speed by `factor` (e.g. `1.5` makes the transition finish in 2/3 time).
    pub fn scaled_speed(self, factor: f32) -> Self {
        if !factor.is_finite() || factor <= 0.0 {
            return self;
        }
        Self {
            duration_secs: self.duration_secs / factor,
            exit_duration_secs: self.exit_duration_secs / factor,
            ..self
        }
    }

    /// Returns the faster exit timing variant for dismiss transitions.
    pub fn exit(self) -> Self {
        Self {
            duration_secs: self.exit_duration_secs,
            exit_duration_secs: self.exit_duration_secs,
            rest_delta: self.rest_delta,
        }
    }
}

/// Wall-clock instant-start ease-out animator with smooth mid-flight retargeting.
#[derive(Clone, Copy, Debug)]
pub(in crate::app) struct Spring {
    from: f32,
    value: f32,
    target: f32,
    elapsed: f32,
    duration: f32,
    params: SpringParams,
    settled: bool,
}

impl Spring {
    /// Creates an animator already settled at `initial` (zero startup motion).
    pub const fn settled(initial: f32, params: SpringParams) -> Self {
        Self {
            from: initial,
            value: initial,
            target: initial,
            elapsed: 0.0,
            duration: 0.0,
            params,
            settled: true,
        }
    }

    /// Animates toward `target` when motion is enabled, or snaps immediately when disabled.
    pub fn animate_to(&mut self, target: f32) {
        if is_enabled() {
            self.set_target(target);
        } else {
            self.snap_to(target);
        }
    }

    /// Animates toward `target` using `params` (preserving current position mid-flight),
    /// or snaps immediately when motion is disabled.
    pub fn animate_to_with(&mut self, target: f32, params: SpringParams) {
        self.params = params;
        self.animate_to(target);
    }

    /// Sets a new target while preserving current position and smoothly retargeting mid-flight.
    ///
    /// Unlike [`Self::animate_to`], this always runs animation regardless of [`is_enabled`].
    pub fn set_target(&mut self, target: f32) {
        if !target.is_finite() {
            return;
        }
        if (target - self.target).abs() <= f32::EPSILON && !self.settled {
            return;
        }
        let distance = (target - self.value).abs();
        if distance <= self.params.rest_delta {
            self.snap_to(target);
            return;
        }

        let base_duration = self.params.duration_secs;
        if !base_duration.is_finite() || base_duration <= 0.0 {
            self.snap_to(target);
            return;
        }

        // When reversing or retargeting mid-flight, scale duration proportionally to
        // remaining travel so partial reversals finish crisply without a slow crawl.
        let prev_span = (self.target - self.from).abs();
        let duration = if !self.settled && prev_span > self.params.rest_delta {
            let ratio = (distance / prev_span).clamp(0.0, 1.0);
            base_duration * ratio.sqrt().clamp(0.45, 1.0)
        } else {
            base_duration
        };

        self.from = self.value;
        self.target = target;
        self.elapsed = 0.0;
        self.duration = duration;
        self.settled = false;
    }

    /// Immediately moves to `value` and settles.
    pub fn snap_to(&mut self, value: f32) {
        let value = if value.is_finite() { value } else { 0.0 };
        self.from = value;
        self.value = value;
        self.target = value;
        self.elapsed = 0.0;
        self.duration = 0.0;
        self.settled = true;
    }

    /// Immediately settles at the current target.
    pub fn snap_to_target(&mut self) {
        self.from = self.target;
        self.value = self.target;
        self.elapsed = self.duration;
        self.settled = true;
    }

    /// Advances the transition by `dt` wall-clock seconds. Returns `true` if still active.
    pub fn step(&mut self, dt: f32) -> bool {
        if self.settled {
            return false;
        }
        if !dt.is_finite() || dt <= 0.0 {
            return !self.settled;
        }
        if !self.duration.is_finite() || self.duration <= 0.0 {
            self.snap_to_target();
            return false;
        }

        self.elapsed += dt;
        // Nearest-frame wall-clock rounding: when remaining time is at most half a frame
        // step, settle on this frame rather than overshooting the target duration by a full frame.
        let snap_margin = (dt * 0.5).max(REMAINING_SNAP_SECS);
        if self.elapsed + snap_margin >= self.duration {
            self.snap_to_target();
            return false;
        }
        let t = (self.elapsed / self.duration).clamp(0.0, 1.0);

        let eased = ease_out(t);
        let next = lerp(self.from, self.target, eased);
        if !next.is_finite() {
            self.snap_to_target();
            return false;
        }

        self.value = next;
        if (self.value - self.target).abs() <= self.params.rest_delta {
            self.snap_to_target();
            false
        } else {
            true
        }
    }

    pub const fn value(&self) -> f32 {
        self.value
    }

    /// Returns the current value clamped to `[0.0, 1.0]`.
    pub fn clamped(&self) -> f32 {
        self.value.clamp(0.0, 1.0)
    }

    /// Returns the current value when motion is enabled, or `logical_target`
    /// directly when motion is disabled (covering direct preference mutations in tests).
    pub fn effective(&self, logical_target: f32) -> f32 {
        if is_enabled() {
            self.value
        } else {
            logical_target
        }
    }

    pub const fn target(&self) -> f32 {
        self.target
    }

    pub const fn is_active(&self) -> bool {
        !self.settled
    }

    pub const fn is_settled(&self) -> bool {
        self.settled
    }
}

/// Manages enter/exit mount lifecycle for modals, popovers, and transient surfaces.
///
/// Uses `enter` timing when opening and a faster `exit` curve when closing so
/// dismiss transitions feel crisp and never linger.
#[derive(Clone, Copy, Debug)]
pub(in crate::app) struct Presence {
    enter: SpringParams,
    exit: SpringParams,
    spring: Spring,
    open: bool,
}

impl Presence {
    /// Creates a presence settled in the closed (`0.0`) state.
    pub fn closed(params: SpringParams) -> Self {
        Self {
            enter: params,
            exit: params.exit(),
            spring: Spring::settled(0.0, params),
            open: false,
        }
    }

    /// Creates a presence settled in the open (`1.0`) state.
    pub fn open(params: SpringParams) -> Self {
        Self {
            enter: params,
            exit: params.exit(),
            spring: Spring::settled(1.0, params),
            open: true,
        }
    }

    /// Overrides the timing parameters used while exiting.
    pub const fn with_exit_params(mut self, exit: SpringParams) -> Self {
        self.exit = exit;
        self
    }

    /// Transitions the logical visibility to `open`, animating enter or faster exit.
    pub fn set_open(&mut self, open: bool) {
        self.open = open;
        if open {
            self.spring.animate_to_with(1.0, self.enter);
        } else {
            self.spring.animate_to_with(0.0, self.exit);
        }
    }

    /// Opens the surface using the enter curve.
    pub fn show(&mut self) {
        self.set_open(true);
    }

    /// Closes the surface using the faster exit curve.
    pub fn hide(&mut self) {
        self.set_open(false);
    }

    /// Restarts an entrance animation from `0.0` toward `1.0` (e.g., switching preview items).
    pub fn restart_open(&mut self) {
        self.open = true;
        self.spring.snap_to(0.0);
        self.spring.animate_to_with(1.0, self.enter);
    }

    /// Immediately snaps the presence to `open` without animation.
    pub fn snap(&mut self, open: bool) {
        self.open = open;
        self.spring.snap_to(if open { 1.0 } else { 0.0 });
    }

    /// Advances the transition by `dt` seconds. Returns `true` if still animating.
    pub fn step(&mut self, dt: f32) -> bool {
        self.spring.step(dt)
    }

    /// Returns the logical open state.
    pub const fn is_open(&self) -> bool {
        self.open
    }

    /// Returns whether the enter or exit transition is currently running.
    pub const fn is_animating(&self) -> bool {
        self.spring.is_active()
    }

    /// Returns normalized visibility progress in `[0.0, 1.0]`.
    pub fn progress(&self) -> f32 {
        let logical = if self.open { 1.0 } else { 0.0 };
        self.spring.effective(logical).clamp(0.0, 1.0)
    }

    /// Returns `true` while logically open or while exit animation is still visible.
    pub fn is_mounted(&self) -> bool {
        self.open || self.progress() > MOUNT_EPSILON
    }

    /// Returns `true` once closed and fully settled at rest (safe to drop cached content).
    pub const fn is_dismissed(&self) -> bool {
        !self.open && self.spring.is_settled()
    }
}

/// Manages a keyed collection of transitions for dynamic disclosures and collapsible cards.
pub(in crate::app) struct SpringMap<K> {
    params: SpringParams,
    springs: HashMap<K, Spring>,
}

impl<K> SpringMap<K> {
    pub fn new(params: SpringParams) -> Self {
        Self {
            params,
            springs: HashMap::new(),
        }
    }

    pub fn is_animating(&self) -> bool {
        self.springs.values().any(Spring::is_active)
    }

    pub fn clear(&mut self) {
        self.springs.clear();
    }
}

impl<K: Eq + Hash> SpringMap<K> {
    /// Starts animating `key` toward `target`, initializing from `current_if_missing` if absent.
    pub fn animate_to(&mut self, key: K, current_if_missing: f32, target: f32) {
        if !is_enabled() {
            self.springs.remove(&key);
            return;
        }
        let spring = self
            .springs
            .entry(key)
            .or_insert_with(|| Spring::settled(current_if_missing, self.params));
        let params = if target < spring.value() {
            self.params.exit()
        } else {
            self.params
        };
        spring.animate_to_with(target, params);
    }

    /// Returns normalized progress `[0.0, 1.0]` for `key`, falling back to `logical_open`.
    pub fn progress(&self, key: &K, logical_open: bool) -> f32 {
        let rest = if logical_open { 1.0 } else { 0.0 };
        if !is_enabled() {
            return rest;
        }
        self.springs.get(key).map_or(rest, Spring::clamped)
    }

    /// Advances all tracked transitions by `dt`. When `prune_settled` is `true`,
    /// removes transitions that have settled so idle entries do not accumulate.
    pub fn advance(&mut self, dt: f32, prune_settled: bool) {
        for spring in self.springs.values_mut() {
            spring.step(dt);
        }
        if prune_settled {
            self.springs.retain(|_, spring| spring.is_active());
        }
    }
}

/// Tracks wall-clock frame-to-frame elapsed time for the desktop animation loop.
#[derive(Default)]
pub(in crate::app) struct Clock {
    last_frame: Option<Instant>,
}

impl Clock {
    /// Records the animation start timestamp when transitioning from idle to active.
    pub fn arm(&mut self, now: Instant) {
        self.last_frame = Some(now);
    }

    /// Computes wall-clock `dt` in seconds for the incoming frame timestamp.
    pub fn tick(&mut self, now: Instant) -> f32 {
        let dt = match self.last_frame {
            Some(previous) => now
                .saturating_duration_since(previous)
                .as_secs_f32()
                .min(MAX_FRAME_DT),
            None => FIRST_FRAME_DT,
        };
        self.last_frame = Some(now);
        dt
    }

    /// Resets the stored frame timestamp once all transitions have settled.
    pub fn reset(&mut self) {
        self.last_frame = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_out_starts_fast_without_ease_in_lag_and_is_monotonic() {
        assert_eq!(ease_out(0.0), 0.0);
        assert_eq!(ease_out(1.0), 1.0);
        // First 15% of duration should already cover >30% of travel (instant-start feel).
        assert!(ease_out(0.15) > 0.30, "ease_out(0.15) = {}", ease_out(0.15));
        assert!(ease_out(0.50) > 0.80, "ease_out(0.50) = {}", ease_out(0.50));

        let mut prev = 0.0;
        for step in 1..=100 {
            let v = ease_out(step as f32 / 100.0);
            assert!(v >= prev && v <= 1.0);
            prev = v;
        }
    }

    #[test]
    fn all_presets_converge_monotonically_within_strict_wall_clock_budgets() {
        let cases = [
            ("MICRO", SpringParams::MICRO, 0.090),
            ("SNAPPY", SpringParams::SNAPPY, 0.110),
            ("SMOOTH", SpringParams::SMOOTH, 0.140),
            ("GENTLE", SpringParams::GENTLE, 0.130),
        ];

        for (name, params, expected_secs) in cases {
            let mut anim = Spring::settled(0.0, params);
            anim.set_target(1.0);
            assert!(anim.is_active(), "{name} should become active");

            let dt = 1.0 / 60.0;
            let mut elapsed = 0.0_f32;

            // First 60Hz frame should show decisive immediate response (>25% progress).
            anim.step(dt);
            elapsed += dt;
            assert!(
                anim.value() > 0.25,
                "{name} first frame should start immediately without ease-in lag: {}",
                anim.value()
            );
            let mut prev = anim.value();

            while anim.is_active() && elapsed < 1.0 {
                anim.step(dt);
                elapsed += dt;
                assert!(
                    anim.value() >= prev - 1e-6 && anim.value() <= 1.0 + 1e-6,
                    "{name} must converge monotonically without overshoot: {} -> {}",
                    prev,
                    anim.value()
                );
                prev = anim.value();
            }

            assert!(anim.is_settled(), "{name} must settle");
            assert_eq!(anim.value(), 1.0);
            assert!(
                elapsed <= expected_secs + dt + 1e-4,
                "{name} settled in {elapsed:.3}s, exceeding budget {expected_secs:.3}s"
            );
        }
    }

    #[test]
    fn pixel_space_transitions_respect_wall_clock_duration() {
        // TabIndicator animates pixel coordinates (e.g. 0px -> 180px) and must finish
        // within the exact MICRO duration instead of dragging a long pixel-space tail.
        let mut x = Spring::settled(0.0, SpringParams::MICRO);
        x.set_target(180.0);

        let dt = 1.0 / 60.0;
        let mut elapsed = 0.0_f32;
        while x.is_active() && elapsed < 0.5 {
            x.step(dt);
            elapsed += dt;
        }
        assert!(x.is_settled());
        assert_eq!(x.value(), 180.0);
        assert!(
            elapsed <= SpringParams::MICRO.duration_secs + dt + 1e-4,
            "pixel-space MICRO took {elapsed:.3}s"
        );
    }

    #[test]
    fn mid_flight_reversal_is_continuous_and_finishes_faster_than_full_run() {
        let mut anim = Spring::settled(0.0, SpringParams::SMOOTH);
        anim.set_target(1.0);

        anim.step(0.045);
        let mid_value = anim.value();
        assert!(mid_value > 0.4 && mid_value < 0.9, "mid={mid_value}");

        // Reverse mid-flight: position stays continuous with zero jump.
        anim.set_target(0.0);
        assert_eq!(anim.value(), mid_value);
        assert!(anim.is_active());

        let dt = 1.0 / 60.0;
        let mut elapsed = 0.0_f32;
        let mut prev = mid_value;
        while anim.is_active() && elapsed < 0.5 {
            anim.step(dt);
            elapsed += dt;
            assert!(anim.value() <= prev + 1e-6);
            prev = anim.value();
        }
        assert!(anim.is_settled());
        assert_eq!(anim.value(), 0.0);
        assert!(elapsed <= SpringParams::SMOOTH.duration_secs + dt);
    }

    #[test]
    fn wall_clock_step_is_frame_rate_independent_and_handles_slow_frames() {
        let mut s60 = Spring::settled(0.0, SpringParams::SMOOTH);
        let mut s240 = Spring::settled(0.0, SpringParams::SMOOTH);
        s60.set_target(1.0);
        s240.set_target(1.0);

        for _ in 0..2 {
            s60.step(1.0 / 60.0);
        }
        for _ in 0..8 {
            s240.step(1.0 / 240.0);
        }

        assert!(
            (s60.value() - s240.value()).abs() < 1e-4,
            "60Hz {} vs 240Hz {}",
            s60.value(),
            s240.value()
        );

        // A single slow frame exceeding the duration settles immediately rather than playing in slow motion.
        let mut slow = Spring::settled(0.0, SpringParams::GENTLE);
        slow.set_target(1.0);
        assert!(!slow.step(0.160));
        assert!(slow.is_settled());
        assert_eq!(slow.value(), 1.0);

        // Under low frame rates (e.g. 15Hz / 66.7ms frame step), settle on the nearest frame
        // when remaining time is less than half a frame instead of overshooting by a full frame.
        let mut low_fps = Spring::settled(0.0, SpringParams::SNAPPY);
        low_fps.set_target(1.0);
        assert!(low_fps.step(FIRST_FRAME_DT));
        assert!(low_fps.step(1.0 / 15.0));
        assert!(!low_fps.step(1.0 / 15.0));
        assert!(low_fps.is_settled());
        assert_eq!(low_fps.value(), 1.0);
    }

    #[test]
    fn guards_non_finite_and_large_dt_safely() {
        let mut spring = Spring::settled(0.0, SpringParams::SMOOTH);
        spring.set_target(f32::NAN);
        assert!(spring.is_settled());
        assert_eq!(spring.value(), 0.0);

        spring.set_target(1.0);
        assert!(spring.step(f32::NAN));
        assert!(spring.step(-0.1));
        assert!(!spring.step(5.0));
        assert!(spring.is_settled());
        assert_eq!(spring.value(), 1.0);
    }

    #[test]
    fn test_mode_defaults_to_instant_settle_and_supports_scoped_opt_in() {
        assert!(!is_enabled());
        let mut spring = Spring::settled(0.0, SpringParams::SNAPPY);
        spring.animate_to(1.0);
        assert!(spring.is_settled());
        assert_eq!(spring.value(), 1.0);

        with_enabled_for_test(true, || {
            assert!(is_enabled());
            let mut active = Spring::settled(0.0, SpringParams::SNAPPY);
            active.animate_to(1.0);
            assert!(active.is_active());
            assert_eq!(active.value(), 0.0);
            active.step(1.0 / 60.0);
            assert!(active.value() > 0.3 && active.value() < 1.0);
        });

        assert!(!is_enabled());
    }

    #[test]
    fn spring_map_prunes_settled_entries() {
        with_enabled_for_test(true, || {
            let mut map = SpringMap::new(SpringParams::SNAPPY);
            map.animate_to("section", 0.0, 1.0);
            assert!(map.is_animating());
            assert_eq!(map.progress(&"section", true), 0.0);

            map.advance(1.0 / 60.0, true);
            assert!(map.is_animating());
            let mid = map.progress(&"section", true);
            assert!(mid > 0.3 && mid < 1.0);

            map.advance(0.2, true);
            assert!(!map.is_animating());
            assert_eq!(map.progress(&"section", true), 1.0);
            assert_eq!(map.progress(&"section", false), 0.0);
        });
    }

    #[test]
    fn presence_exits_faster_than_enter_and_tracks_mount_lifecycle() {
        with_enabled_for_test(true, || {
            let mut p = Presence::closed(SpringParams::GENTLE);
            assert!(!p.is_mounted());
            assert!(p.is_dismissed());

            p.show();
            assert!(p.is_open());
            assert!(p.is_mounted());
            assert!(p.is_animating());

            let mut enter_frames = 0_u32;
            while p.step(1.0 / 60.0) && enter_frames < 30 {
                enter_frames += 1;
            }
            assert_eq!(p.progress(), 1.0);
            assert!(
                enter_frames <= 9,
                "GENTLE enter should finish in <=9 frames at 60Hz, got {enter_frames}"
            );

            p.hide();
            assert!(!p.is_open());
            assert!(p.is_mounted());
            assert!(!p.is_dismissed());

            let mut exit_frames = 0_u32;
            while p.step(1.0 / 60.0) && exit_frames < 30 {
                exit_frames += 1;
            }
            assert!(
                exit_frames < enter_frames,
                "exit ({exit_frames}) should settle faster than enter ({enter_frames})"
            );
            assert!(
                exit_frames <= 7,
                "GENTLE exit should finish in <=7 frames at 60Hz, got {exit_frames}"
            );
            assert!(!p.is_mounted());
            assert!(p.is_dismissed());
            assert_eq!(p.progress(), 0.0);
        });
        assert!((backdrop_alpha(1.0, false) - 0.26).abs() < 1e-6);
        assert!((backdrop_alpha(1.0, true) - 0.52).abs() < 1e-6);
    }
}
