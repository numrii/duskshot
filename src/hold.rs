//! Keeping a region drag from spilling onto the next monitor.
//!
//! Where two monitors meet, overshooting by a few pixels would take the region across. So
//! the border is sticky (`Hold::frame`): the region stays at it until the pointer is
//! clearly past. This goes by where the pointer is and nothing else, so it is the same for
//! any mouse, pen or program.
//! Where monitors do not line up, Windows, or a tool such as DisplayFusion, may move the
//! pointer a long way to get it across, and the region would jump with it. So during a
//! drag the pointer can cross only where the monitors touch (`Hold::area`, `Clip`).

use eframe::egui::{pos2, vec2, Pos2, Rect};
use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
use windows_sys::Win32::UI::WindowsAndMessaging::{ClipCursor, GetClipCursor};

/// How far past the border the pointer must be, in pixels, for the region to follow.
const STICKY: f32 = 60.0;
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

/// The middle of the pixel at `p`, so that it is on one monitor only.
fn pixel(p: Pos2) -> Pos2 {
    p.round() + vec2(0.5, 0.5)
}

/// One drag's hold on its monitor.
pub struct Hold {
    /// The monitor the drag started on, in desktop pixels.
    pub monitor: Rect,
    /// All of them.
    monitors: Vec<Rect>,
    /// Clearly past the border: the region may cover several monitors, until the pointer
    /// is back on its own.
    pub crossed: bool,
}

impl Hold {
    pub fn new(monitor: Rect, monitors: &[Rect]) -> Self {
        Self { monitor, monitors: monitors.to_vec(), crossed: false }
    }

    /// The pointer is at `p`.
    pub fn frame(&mut self, p: Pos2) {
        let (m, p) = (self.monitor, pixel(p));
        if m.contains(p) {
            self.crossed = false;
        } else if !m.expand(STICKY).contains(p) {
            self.crossed = true;
        }
    }

    /// Where the pointer, now at `p`, may go next: its monitor and, from the last pixel
    /// before another one, the stretch where the two touch. Every point of that is on a
    /// monitor, so no single movement, however fast, can end where there is none and have
    /// the pointer moved elsewhere. `None` if it is on no monitor.
    pub fn area(&self, p: Pos2) -> Option<Rect> {
        let p = pixel(p);
        let on = |p: Pos2| self.monitors.iter().find(|m| m.contains(p)).copied();
        let m = on(p)?;
        let (x, y) = (edge_at(p.x - 0.5, m.min.x, m.max.x), edge_at(p.y - 0.5, m.min.y, m.max.y));
        let step = |x: i8, y: i8| on(p + vec2(f32::from(x), f32::from(y))).filter(|o| *o != m);
        let (beside, above) = (step(x, 0), step(0, y));
        let all = [beside, above].into_iter().flatten().fold(m, Rect::union);
        if all != m && self.covered(all) {
            return Some(all);
        }
        // On the last shared row or column, with more of this monitor after it, the
        // pointer is kept here instead: limited to the stretch, it could not go on along
        // the border.
        let shared = |v: f32, (lo, hi): (f32, f32), (o_lo, o_hi): (f32, f32)| {
            let (from, to) = (lo.max(o_lo), hi.min(o_hi));
            let ends = from > lo && v < from + 1.0 || to < hi && v > to - 1.0;
            (!ends).then_some((from, to))
        };
        if let Some(o) = beside {
            let rows = shared(p.y, (m.min.y, m.max.y), (o.min.y, o.max.y));
            return Some(rows.map_or(m, |(a, b)| {
                Rect::from_min_max(pos2(m.min.x.min(o.min.x), a), pos2(m.max.x.max(o.max.x), b))
            }));
        }
        if let Some(o) = above {
            let columns = shared(p.x, (m.min.x, m.max.x), (o.min.x, o.max.x));
            return Some(columns.map_or(m, |(a, b)| {
                Rect::from_min_max(pos2(a, m.min.y.min(o.min.y)), pos2(b, m.max.y.max(o.max.y)))
            }));
        }
        // Two monitors touching only at this corner: the way on is diagonal.
        Some(step(x, y).filter(|_| x != 0 && y != 0).map_or(m, |o| m.union(o)))
    }

    /// Whether every pixel of `area` is on a monitor.
    fn covered(&self, area: Rect) -> bool {
        let size = |r: Rect| f64::from(r.width().max(0.0)) * f64::from(r.height().max(0.0));
        self.monitors.iter().map(|m| size(m.intersect(area))).sum::<f64>() > size(area) - 1.0
    }
}

/// The monitors connected now, in screen pixels.
pub fn connected() -> Vec<RECT> {
    unsafe extern "system" fn add(_: HMONITOR, _: HDC, rect: *mut RECT, list: LPARAM) -> BOOL {
        unsafe { (*(list as *mut Vec<RECT>)).push(*rect) };
        1
    }
    let mut list: Vec<RECT> = Vec::new();
    unsafe { EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(add), std::ptr::from_mut(&mut list) as LPARAM) };
    list
}

/// Whether `monitors`, in pixels from `left`, `top` on the screen, are exactly the ones in
/// `now`. A capture kept for later may be opened after they were changed.
pub fn same_layout(monitors: &[Rect], left: i32, top: i32, now: &[RECT]) -> bool {
    monitors.len() == now.len()
        && now.iter().all(|r| {
            let at = |x: i32, y: i32| pos2((x - left) as f32, (y - top) as f32);
            monitors.contains(&Rect::from_min_max(at(r.left, r.top), at(r.right, r.bottom)))
        })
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

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
        Rect::from_min_max(pos2(x0, y0), pos2(x1, y1))
    }

    /// A portrait monitor left of a landscape one that starts lower and ends higher.
    fn uneven() -> (Rect, Rect, Hold) {
        let (left, right) = (rect(0.0, 0.0, 1440.0, 2560.0), rect(1440.0, 336.0, 4000.0, 1776.0));
        (left, right, Hold::new(left, &[right, left]))
    }

    #[test]
    fn the_border_is_sticky_until_clearly_past_it() {
        let (_, _, mut hold) = uneven();
        let mut at = |x: f32| {
            hold.frame(pos2(x, 900.0));
            hold.crossed
        };
        assert!(!at(1439.0) && !at(1440.0) && !at(1499.0));
        assert!(at(1500.0));
        // Past it, the region can end close to the border from the other side.
        assert!(at(1441.0) && at(1440.0));
        // Back on its own monitor it is sticky again.
        assert!(!at(1439.0) && !at(1470.0));
        // One quick movement is enough.
        assert!(at(3000.0));
    }

    #[test]
    fn the_pointer_crosses_only_where_the_monitors_touch() {
        let (left, right, hold) = uneven();
        let at = |x: f32, y: f32| hold.area(pos2(x, y));
        let both = Some(rect(0.0, 336.0, 4000.0, 1776.0));
        // At the border, level with each other, from either side.
        assert_eq!(at(1439.0, 900.0), both);
        assert_eq!(at(1438.9999, 900.0), both);
        assert_eq!(at(1440.0, 900.0), both);
        // Away from it, above and below.
        assert_eq!(at(1438.0, 900.0), Some(left));
        assert_eq!(at(1439.0, 200.0), Some(left));
        assert_eq!(at(1439.0, 2000.0), Some(left));
        assert_eq!(at(1500.0, 900.0), Some(right));
        // Sliding along the border past the end of the other monitor.
        assert_eq!(at(1439.0, 1774.0), both);
        assert_eq!(at(1439.0, 1775.0), Some(left));
        assert_eq!(at(1439.0, 336.0), Some(left));
        // The same rows are the other monitor's own first and last.
        assert_eq!(at(1440.0, 1775.0), both);
        assert_eq!(at(5000.0, 900.0), None);
    }

    #[test]
    fn the_pointer_can_never_leave_the_monitors() {
        // Uneven, stacked off centre, in an L, and around a gap.
        let layouts: [&[Rect]; 4] = [
            &[rect(0.0, 0.0, 14.0, 25.0), rect(14.0, 3.0, 40.0, 17.0)],
            &[rect(5.0, 0.0, 20.0, 10.0), rect(0.0, 10.0, 30.0, 22.0)],
            &[rect(0.0, 0.0, 10.0, 10.0), rect(10.0, 0.0, 20.0, 10.0), rect(0.0, 10.0, 10.0, 20.0)],
            &[rect(0.0, 0.0, 10.0, 30.0), rect(10.0, 0.0, 20.0, 12.0), rect(10.0, 15.0, 24.0, 30.0)],
        ];
        for monitors in layouts {
            let hold = Hold::new(monitors[0], monitors);
            // Every pixel can be reached from the first, a step at a time.
            let mut seen = vec![monitors[0].min];
            let mut next = 0;
            while let Some(&p) = seen.get(next) {
                next += 1;
                let area = hold.area(p).unwrap();
                assert!(hold.covered(area), "{area:?} at {p:?}");
                assert!(area.contains(pixel(p)));
                for d in [vec2(1.0, 0.0), vec2(-1.0, 0.0), vec2(0.0, 1.0), vec2(0.0, -1.0)] {
                    if area.contains(pixel(p + d)) && !seen.contains(&(p + d)) {
                        seen.push(p + d);
                    }
                }
            }
            assert_eq!(seen.len() as f32, monitors.iter().map(|m| m.area()).sum::<f32>());
        }
    }

    #[test]
    fn lined_up_monitors_are_open_to_each_other() {
        let (a, b) = (rect(0.0, 0.0, 100.0, 100.0), rect(100.0, 0.0, 200.0, 100.0));
        let (c, d) = (a.translate(vec2(0.0, 100.0)), b.translate(vec2(0.0, 100.0)));
        // Down to the very corner.
        assert_eq!(Hold::new(a, &[a, b]).area(pos2(99.0, 99.0)), Some(a.union(b)));
        assert_eq!(Hold::new(a, &[a, b, c, d]).area(pos2(99.0, 99.0)), Some(a.union(d)));
    }

    #[test]
    fn monitors_touching_at_a_corner_can_be_crossed() {
        let (a, b) = (rect(0.0, 0.0, 100.0, 100.0), rect(100.0, 100.0, 200.0, 200.0));
        let hold = Hold::new(a, &[a, b]);
        assert_eq!(hold.area(pos2(99.0, 99.0)), Some(a.union(b)));
        assert_eq!(hold.area(pos2(99.0, 98.0)), Some(a));
    }

    #[test]
    fn a_changed_layout_is_noticed() {
        let (left, right, _) = uneven();
        let r = |left, top, right, bottom| RECT { left, top, right, bottom };
        let (portrait, landscape) = (r(-1440, -336, 0, 2224), r(0, 0, 2560, 1440));
        let same = |now: &[RECT]| same_layout(&[right, left], -1440, -336, now);
        assert!(same(&[portrait, landscape]) && same(&[landscape, portrait]));
        assert!(!same(&[landscape]));
        assert!(!same(&[portrait, r(0, 0, 1920, 1080)]));
        assert!(!same(&[portrait, landscape, r(2560, 0, 4480, 1080)]));
    }

    #[test]
    fn finds_the_connected_monitors() {
        assert!(connected().iter().all(|r| r.right > r.left && r.bottom > r.top));
    }
}
