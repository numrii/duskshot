//! Keeping the pointer on the monitor a region drag started on.
//!
//! Where two monitors meet, overshooting by a few pixels would spill the region onto the
//! next one. Where they do not line up it is worse: there Windows, or a tool such as
//! DisplayFusion, may move the pointer a long way to get it across, and the region jumps
//! with it. So during a drag the pointer is confined to its monitor (`Clip`), and a
//! deliberate push against the edge lets it through (`Hold`). For the rest of that drag it
//! may go back and forth, but still only where the monitors touch.
//! Held in place, the pointer reports no movement, so the push is measured from the
//! mouse's own motion (`RawMouse`). Those messages come thousands a second from a fast
//! mouse, so they are only asked for while a drag is up against such an edge.

use std::cell::Cell;

use eframe::egui::{pos2, vec2, Pos2, Rect, Vec2};
use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RIDEV_REMOVE, RID_INPUT,
    RIM_TYPEMOUSE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{ClipCursor, GetClipCursor, SystemParametersInfoW, SPI_GETMOUSESPEED};

/// How far the mouse must be pushed against an edge to cross it, in the pixels the
/// pointer would have moved (see `speed_factor`): about 3 mm with an 800 dpi mouse.
const PUSH: f32 = 100.0;
/// Seconds after reaching an edge before a push counts: the overshoot of a quick drag up
/// to it is over by then, however finely the mouse counts.
const SETTLE: f64 = 0.15;
/// How fast a push must go to get anywhere, in the same pixels per second: a push wears
/// off at this rate, so a hand that drifts while lining up an edge never adds up to one.
const DRIFT: f32 = 200.0;
/// A pause this long (seconds) ends a push; the next one starts from nothing.
const PAUSE: f64 = 0.25;
/// Frames in which something moves the pointer, or tries to, without the mouse reporting
/// any motion, after which whatever it is is taken not to be a mouse.
const SILENT_FRAMES: u8 = 10;
/// Slack for positions that went through egui's points and back.
const ROUNDING: f32 = 0.01;

/// Which edge of `lo..hi` the pixel at `v` lies against: -1 = the first pixel, 1 = the
/// last, 0 = neither.
pub fn edge_at(v: f32, lo: f32, hi: f32) -> i8 {
    if v <= lo + ROUNDING {
        -1
    } else if v >= hi - 1.0 - ROUNDING {
        1
    } else {
        0
    }
}

/// One drag's hold on its monitor.
pub struct Hold {
    /// The monitor the drag started on, in desktop pixels.
    pub monitor: Rect,
    /// The others.
    others: Vec<Rect>,
    /// The edges the pointer was against last frame.
    was_at: (i8, i8),
    /// When it got there.
    arrived: f64,
    /// How far the current push has got, and when it last got further.
    pub push: f32,
    pushed_at: f64,
    /// When the last frame was.
    seen: f64,
    /// Frames so far without a word from the mouse (see `SILENT_FRAMES`).
    silent: u8,
    /// Pushed through: the region may cover several monitors until the drag ends.
    pub crossed: bool,
    /// Not held at all: whatever moves the pointer is not a mouse.
    free: bool,
    /// The monitor the pointer is on, and where it was last seen.
    on: Rect,
    last: Pos2,
}

impl Hold {
    pub fn new(monitor: Rect, monitors: &[Rect]) -> Self {
        let others = monitors.iter().copied().filter(|m| *m != monitor).collect();
        Self {
            monitor,
            others,
            was_at: (0, 0),
            arrived: 0.0,
            push: 0.0,
            pushed_at: 0.0,
            seen: 0.0,
            silent: 0,
            crossed: false,
            free: false,
            on: monitor,
            last: monitor.center(),
        }
    }

    /// Stop holding the pointer for the rest of the drag.
    pub fn let_go(&mut self) {
        (self.crossed, self.free) = (true, true);
    }

    /// Where the pointer may go, if it is limited: the drag's monitor or, once pushed
    /// through, the one it is on and those right beside it from where it is. Going on
    /// from anywhere else would invite the jump again.
    pub fn area(&self) -> Option<Rect> {
        if self.free {
            return None;
        }
        if !self.crossed {
            return Some(self.monitor);
        }
        let (m, p) = (self.on, self.last.round() + vec2(0.5, 0.5));
        let (x, y) = (edge_at(self.last.x, m.min.x, m.max.x), edge_at(self.last.y, m.min.y, m.max.y));
        let (left, right, up, down) = (m.min.x - 0.5, m.max.x + 0.5, m.min.y - 0.5, m.max.y + 0.5);
        let mut next = vec![pos2(left, p.y), pos2(right, p.y), pos2(p.x, up), pos2(p.x, down)];
        if x != 0 && y != 0 {
            next.push(pos2(if x < 0 { left } else { right }, if y < 0 { up } else { down }));
        }
        let beside = self.others.iter().chain([&self.monitor]).filter(|o| next.iter().any(|n| o.contains(*n)));
        Some(beside.fold(m, |area, o| area.union(*o)))
    }

    /// Whether the pointer is up against an edge with another monitor right beyond it.
    /// Elsewhere there is nothing to cross onto, and letting go would invite the jump.
    pub fn at_edge(&self) -> bool {
        !self.crossed && self.was_at != (0, 0)
    }

    /// Per frame: the pointer is at `p`, something `moved` it since the last frame or not
    /// (even if it was held in place, see `RawMouse::take_moved`), and the mouse reported
    /// `motion`. A pen, a remote session or a virtual machine only
    /// says where the pointer is and could never push through, so it is let go.
    pub fn frame(&mut self, p: Pos2, moved: bool, motion: Option<Motion>, now: f64) {
        let pixel = p.round() + vec2(0.5, 0.5);
        if let Some(on) = self.others.iter().chain([&self.monitor]).find(|m| m.contains(pixel)) {
            (self.on, self.last) = (*on, p);
        }
        match motion {
            Some(Motion { absolute: true, .. }) => self.let_go(),
            Some(_) => self.silent = 0,
            None if moved && self.at_edge() => {
                self.silent += 1;
                if self.silent >= SILENT_FRAMES {
                    self.let_go();
                }
            }
            None => {}
        }
        let motion = motion.map_or(Vec2::ZERO, |m| m.by);
        let m = self.monitor;
        // The middle of the pixel `dx`, `dy` further on.
        let beyond = |dx: i8, dy: i8| {
            let next = p.round() + vec2(f32::from(dx) + 0.5, f32::from(dy) + 0.5);
            self.others.iter().any(|o| o.contains(next))
        };
        let (x, y) = (edge_at(p.x, m.min.x, m.max.x), edge_at(p.y, m.min.y, m.max.y));
        let straight = (if beyond(x, 0) { x } else { 0 }, if beyond(0, y) { y } else { 0 });
        // In a corner that only touches another monitor's corner, the way on is diagonal.
        let corner = straight == (0, 0) && x != 0 && y != 0 && beyond(x, y);
        let at = if corner { (x, y) } else { straight };
        if at != (0, 0) && self.was_at == (0, 0) {
            self.arrived = now;
        }
        if at == (0, 0) || now - self.pushed_at > PAUSE {
            self.push = 0.0;
        }
        // Only movement made while already against the edge, so arriving fast does not
        // count as a push. Nor does sliding along the edge: what goes outward counts in
        // full when it is as much as what goes along it, less and less below that, and
        // not at all from half as much.
        let outward = |at: i8, was: i8, d: f32, along: f32| {
            let out = d * f32::from(at);
            if at == 0 || at != was {
                0.0
            } else if out > 0.0 && out < along.abs() {
                out * (2.0 * out / along.abs() - 1.0).max(0.0)
            } else {
                out
            }
        };
        let out = if now - self.arrived < SETTLE {
            0.0
        } else if !corner {
            outward(at.0, self.was_at.0, motion.x, motion.y) + outward(at.1, self.was_at.1, motion.y, motion.x)
        } else if at == self.was_at {
            // Nowhere to slide to: whatever goes outward along either axis counts.
            let (dx, dy) = (motion.x * f32::from(x), motion.y * f32::from(y));
            if dx.abs() > dy.abs() { dx } else { dy }
        } else {
            0.0
        };
        let worn = DRIFT * (now - self.seen) as f32;
        self.seen = now;
        self.push = ((self.push - worn).max(0.0) + out).max(0.0);
        if out > 0.0 {
            self.pushed_at = now;
        }
        self.was_at = at;
        self.crossed |= self.push >= PUSH;
    }
}

/// The pointer confined to a rectangle of the screen; let go when dropped.
#[derive(Default)]
pub struct Clip {
    active: bool,
}

impl Clip {
    /// Confine the pointer to `area` (screen pixels), or let it go. Cheap to call every
    /// frame, which puts the limit back if something else lifted it.
    pub fn set(&mut self, area: Option<RECT>) {
        match area {
            Some(want) => unsafe {
                let mut now: RECT = std::mem::zeroed();
                let same = GetClipCursor(&mut now) != 0
                    && (now.left, now.top, now.right, now.bottom) == (want.left, want.top, want.right, want.bottom);
                if !same {
                    ClipCursor(&want);
                }
                self.active = true;
            },
            None if self.active => {
                unsafe { ClipCursor(std::ptr::null()) };
                self.active = false;
            }
            None => {}
        }
    }
}

impl Drop for Clip {
    fn drop(&mut self) {
        self.set(None);
    }
}

/// What the mouse itself reported since last asked.
#[derive(Clone, Copy, Default)]
pub struct Motion {
    /// How far it moved: in its own counts as they arrive, in the pixels they stand for
    /// once taken (see `RawMouse::take`).
    pub by: Vec2,
    /// It reports positions instead of movement.
    pub absolute: bool,
}

thread_local! {
    static MOTION: Cell<Option<Motion>> = const { Cell::new(None) };
    static MOVED: Cell<bool> = const { Cell::new(false) };
}

/// The mouse's own motion, sent to a window as `WM_INPUT` while switched on.
#[derive(Default)]
pub struct RawMouse {
    on: bool,
    /// See `speed_factor`; read whenever this is switched on.
    factor: f32,
}

/// Pointer pixels per mouse count at the Windows pointer speed `speed` (1 to 20), without
/// acceleration. Someone with a high-dpi mouse often turns that down, so their counts are
/// worth less. Limited so that a push is never shorter than `PUSH` counts, nor endless at
/// the slowest speeds.
fn speed_factor(speed: i32) -> f32 {
    let factor = match speed {
        ..=2 => 0.0625,
        3..=10 => (speed - 2) as f32 / 8.0,
        _ => 1.0,
    };
    factor.clamp(0.125, 1.0)
}

impl RawMouse {
    /// Start or stop the messages to `hwnd`.
    pub fn set(&mut self, hwnd: HWND, on: bool) {
        if on == self.on {
            return;
        }
        if on {
            let mut speed = 10i32;
            unsafe { SystemParametersInfoW(SPI_GETMOUSESPEED, 0, std::ptr::from_mut(&mut speed).cast(), 0) };
            self.factor = speed_factor(speed);
        }
        // Generic desktop page, mouse. Removing takes no window.
        let device = RAWINPUTDEVICE {
            usUsagePage: 1,
            usUsage: 2,
            dwFlags: if on { 0 } else { RIDEV_REMOVE },
            hwndTarget: if on { hwnd } else { std::ptr::null_mut() },
        };
        let done = unsafe { RegisterRawInputDevices(&device, 1, size_of::<RAWINPUTDEVICE>() as u32) } != 0;
        // Without it no push could be felt: let the pointer through instead.
        MOTION.set((on && !done).then_some(Motion { absolute: true, ..Motion::default() }));
        self.on = on;
    }

    /// The motion since the last call, in pointer pixels, if the mouse reported any.
    pub fn take(&self) -> Option<Motion> {
        MOTION.take().map(|m| Motion { by: m.by * self.factor, ..m })
    }

    /// Whether a `WM_MOUSEMOVE` arrived since the last call. Windows sends one even when
    /// the pointer is held where it was, which the app itself is not told about: all there
    /// is to see of a program that sets the pointer's position and pushes at an edge.
    pub fn take_moved() -> bool {
        MOVED.take()
    }

    /// A `WM_MOUSEMOVE` message arrived.
    pub fn on_move() {
        MOVED.set(true);
    }

    /// A `WM_INPUT` message arrived: add up what it says.
    pub fn on_input(lparam: LPARAM) {
        let mut data: RAWINPUT = unsafe { std::mem::zeroed() };
        let mut size = size_of::<RAWINPUT>() as u32;
        let header = size_of::<RAWINPUTHEADER>() as u32;
        let read = unsafe {
            GetRawInputData(lparam as _, RID_INPUT, std::ptr::from_mut(&mut data).cast(), &mut size, header)
        };
        if read == u32::MAX || read == 0 || data.header.dwType != RIM_TYPEMOUSE {
            return;
        }
        let mouse = unsafe { data.data.mouse };
        let mut sum = MOTION.get().unwrap_or_default();
        // MOUSE_MOVE_ABSOLUTE
        if mouse.usFlags & 1 != 0 {
            sum.absolute = true;
        } else {
            sum.by += vec2(mouse.lLastX as f32, mouse.lLastY as f32);
        }
        MOTION.set(Some(sum));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn by(x: f32, y: f32) -> Option<Motion> {
        Some(Motion { by: vec2(x, y), absolute: false })
    }

    /// A portrait monitor left of a landscape one that starts lower and ends higher.
    fn portrait() -> Hold {
        let portrait = Rect::from_min_max(pos2(0.0, 0.0), pos2(1440.0, 2560.0));
        let landscape = Rect::from_min_max(pos2(1440.0, 336.0), pos2(4000.0, 1776.0));
        Hold::new(portrait, &[landscape, portrait])
    }

    #[test]
    fn a_steady_push_crosses_but_arriving_fast_does_not() {
        let mut hold = portrait();
        // A fast flick up to the edge: that frame's motion is the way there.
        hold.frame(pos2(1439.0, 900.0), true, by(900.0, 0.0), 1.0);
        assert!(!hold.crossed);
        // Nor does the rest of the flick, however many counts a fine mouse makes of it.
        for i in 1..7 {
            hold.frame(pos2(1439.0, 900.0), true, by(300.0, 5.0), 1.0 + f64::from(i) * 0.02);
        }
        assert!(!hold.crossed);
        for i in 0..5 {
            assert!(!hold.crossed);
            hold.frame(pos2(1439.0, 900.0), true, by(PUSH / 4.0, 5.0), 1.2 + f64::from(i) * 0.02);
        }
        assert!(hold.crossed);
        // Through for the rest of the drag.
        hold.frame(pos2(700.0, 900.0), true, by(-800.0, 0.0), 1.4);
        assert!(hold.crossed);
    }

    #[test]
    fn once_through_the_pointer_crosses_only_where_the_monitors_touch() {
        let mut hold = portrait();
        let (left, right) = (hold.monitor, hold.others[0]);
        let mut at = |x: f32, y: f32| {
            hold.frame(pos2(x, y), true, None, 1.0);
            hold.area()
        };
        assert_eq!(at(1439.0, 900.0), Some(left));
        hold.crossed = true;
        let mut at = |x: f32, y: f32| {
            hold.frame(pos2(x, y), true, None, 1.0);
            hold.area()
        };
        // Level with the other monitor, both ways.
        assert_eq!(at(1439.0, 900.0), Some(left.union(right)));
        assert_eq!(at(1500.0, 900.0), Some(left.union(right)));
        assert_eq!(at(1439.0, 336.0), Some(left.union(right)));
        assert_eq!(at(1439.0, 1775.0), Some(left.union(right)));
        // Back on the left, above and below it: not across.
        assert_eq!(at(1439.0, 335.0), Some(left));
        assert_eq!(at(1439.0, 1776.0), Some(left));
        assert_eq!(at(700.0, 2000.0), Some(left));
        // Something that is not a mouse goes where it likes.
        hold.let_go();
        assert_eq!(hold.area(), None);
    }

    #[test]
    fn a_push_allows_for_the_pointer_speed() {
        assert_eq!([1, 4, 6, 10, 20].map(speed_factor), [0.125, 0.25, 0.5, 1.0, 1.0]);
    }

    #[test]
    fn monitors_touching_at_a_corner_can_be_crossed() {
        let a = Rect::from_min_max(pos2(0.0, 0.0), pos2(1000.0, 1000.0));
        let b = Rect::from_min_max(pos2(1000.0, 1000.0), pos2(2000.0, 2000.0));
        let step = PUSH / 4.0;
        for push in [by(step, step), by(step, 0.0), by(0.0, step)] {
            let mut hold = Hold::new(a, &[a, b]);
            hold.frame(pos2(999.0, 999.0), true, by(900.0, 900.0), 1.0);
            assert!(hold.at_edge() && !hold.crossed);
            for i in 0..5 {
                assert!(!hold.crossed);
                hold.frame(pos2(999.0, 999.0), false, push, 1.2 + f64::from(i) * 0.02);
            }
            assert!(hold.crossed);
        }
        // Not from the edges beside that corner, nor by pulling away from it.
        let mut hold = Hold::new(a, &[a, b]);
        for i in 0..50 {
            hold.frame(pos2(999.0, 990.0), false, by(50.0, 0.0), 1.0 + f64::from(i) * 0.02);
        }
        assert!(!hold.at_edge());
        for i in 0..50 {
            hold.frame(pos2(999.0, 999.0), false, by(-50.0, 10.0), 3.0 + f64::from(i) * 0.02);
        }
        assert!(!hold.crossed);
    }

    #[test]
    fn a_diagonal_push_crosses_too() {
        let frames = |x: f32, y: f32| {
            let mut hold = portrait();
            hold.frame(pos2(1439.0, 400.0), true, None, 1.0);
            (0..50).find(|&i| {
                hold.frame(pos2(1439.0, 400.0 + i as f32), true, by(x * PUSH / 200.0, y * PUSH / 200.0), 1.2 + f64::from(i) * 0.01);
                hold.crossed
            })
        };
        // Straight, at 45 and at 50 degrees: the steeper, the longer it takes.
        assert_eq!(frames(40.0, 0.0), Some(5));
        assert_eq!(frames(40.0, 40.0), Some(5));
        assert_eq!(frames(40.0, 48.0), Some(8));
        assert_eq!(frames(40.0, -48.0), Some(8));
        // Mostly along the edge.
        assert_eq!(frames(40.0, 90.0), None);
    }

    #[test]
    fn drifting_outward_slowly_does_not_cross() {
        // Ten seconds against the edge, moving outward at `speed` pixels a second.
        let crosses = |speed: f32| {
            let mut hold = portrait();
            (0..1000).any(|i| {
                hold.frame(pos2(1439.0, 900.0), true, by(speed / 100.0, 0.0), 1.0 + f64::from(i) * 0.01);
                hold.crossed
            })
        };
        assert!(!crosses(DRIFT * 0.9));
        assert!(crosses(DRIFT * 1.5));
    }

    #[test]
    fn nudges_sliding_and_outer_edges_do_not_cross() {
        let mut hold = portrait();
        // Small nudges with pauses between never add up.
        for i in 0..20 {
            hold.frame(pos2(1439.0, 900.0), true, by(30.0, 0.0), f64::from(i) * 0.5);
        }
        assert!(!hold.crossed);
        // Sliding down along the edge, drifting outward.
        for i in 0..50 {
            hold.frame(pos2(1439.0, 900.0 + i as f32), true, by(20.0, 40.0), 20.0 + f64::from(i) * 0.01);
        }
        assert!(!hold.crossed);
        // Right edge, but below where the other monitor ends.
        for i in 0..50 {
            hold.frame(pos2(1439.0, 1936.0), true, by(40.0, 0.0), 25.0 + f64::from(i) * 0.01);
        }
        assert!(!hold.crossed && !hold.at_edge());
        // No monitor lies further left.
        for i in 0..50 {
            hold.frame(pos2(0.0, 900.0), true, by(-40.0, 0.0), 30.0 + f64::from(i) * 0.01);
        }
        assert!(!hold.crossed);
    }

    #[test]
    fn only_a_mouse_is_held() {
        let edge = |i: u8| pos2(1439.0, 900.0 + f32::from(i));
        // A remote session gives positions.
        let mut hold = portrait();
        hold.frame(edge(0), true, Some(Motion { absolute: true, ..Motion::default() }), 1.0);
        assert!(hold.crossed);
        // A pen gives nothing at all.
        let mut hold = portrait();
        for i in 0..=SILENT_FRAMES {
            assert!(!hold.crossed);
            hold.frame(edge(i), true, None, 1.0);
        }
        assert!(hold.crossed);
        // Nor does a program that sets the position, pushing straight at the edge.
        let mut hold = portrait();
        for _ in 0..=SILENT_FRAMES {
            assert!(!hold.crossed);
            hold.frame(edge(0), true, None, 1.0);
        }
        assert!(hold.crossed);
        // A mouse resting against the edge stays held.
        let mut hold = portrait();
        for _ in 0..50 {
            hold.frame(edge(0), false, None, 1.0);
        }
        assert!(hold.at_edge());
    }
}
