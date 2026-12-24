//! Where the overlay's UI elements go around the selection. Pure logic in
//! physical pixels; sizes are already scaled for the monitor.

use crate::geometry::{Rect, RectF};

/// The size label: above the selection's top-left corner. Where one of the
/// toolbars in `bars` is in the way, above that toolbar or beside it. Inside
/// the selection when there is no room on the monitor.
pub fn size_label(
    sel: Rect,
    monitor: Rect,
    width: f32,
    height: f32,
    gap: f32,
    bars: &[RectF],
) -> RectF {
    let mon = RectF::from(monitor);
    let at = |left, top| RectF::sized(left, top, width, height).snapped();
    let left = (sel.left as f32).clamp(mon.left, (mon.right - width).max(mon.left));
    let above = sel.top as f32 - gap - height;
    let wanted = at(left, above);
    let inside = at(
        left + gap,
        (sel.top as f32 + gap).clamp(mon.top, (mon.bottom - height).max(mon.top)),
    );
    let fits = |r: &RectF| {
        r.left >= mon.left
            && r.top >= mon.top
            && r.right <= mon.right
            && r.bottom <= mon.bottom
            && !bars.iter().any(|bar| bar.overlaps(*r))
    };
    if fits(&wanted) {
        return wanted;
    }
    bars.iter()
        .filter(|bar| bar.overlaps(wanted))
        .flat_map(|bar| {
            [
                at(left, bar.top - gap - height),
                at(bar.left - gap - width, above),
                at(bar.right + gap, above),
            ]
        })
        .find(fits)
        .unwrap_or(inside)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::toolbar;

    const MONITOR: Rect = Rect::new(0, 0, 1920, 1080);

    fn label(sel: Rect, bars: &[RectF]) -> RectF {
        size_label(sel, MONITOR, 80.0, 24.0, 8.0, bars)
    }

    #[test]
    fn label_sits_above_the_selection() {
        let r = label(Rect::new(100, 200, 400, 500), &[]);
        assert_eq!(r, RectF::new(100.0, 168.0, 180.0, 192.0));
    }

    #[test]
    fn label_moves_inside_at_the_top_edge() {
        let r = label(Rect::new(100, 10, 400, 500), &[]);
        assert_eq!(r, RectF::new(108.0, 18.0, 188.0, 42.0));
    }

    #[test]
    fn label_stays_on_the_monitor() {
        let r = label(Rect::new(1900, 200, 1920, 300), &[]);
        assert_eq!((r.left, r.right), (1840.0, 1920.0));
    }

    #[test]
    fn label_stays_clear_of_the_toolbars() {
        // Every size and place of a selection that leaves room for the
        // label somewhere around it.
        for size in [10, 40, 90, 120, 200, 600] {
            for left in (100..1800 - size).step_by(50) {
                for top in (100..=1080 - size).step_by(20) {
                    let sel = Rect::new(left, top, left + size, top + size);
                    let bars = toolbar::toolbars(sel, MONITOR, 1.0, false);
                    let bars = [bars.tools.rect, bars.actions.rect];
                    let r = label(sel, &bars);
                    assert!(
                        !bars.iter().any(|bar| bar.overlaps(r)),
                        "{sel:?}: {r:?} under {bars:?}"
                    );
                    assert!(r.left >= 0.0 && r.right <= 1920.0);
                    assert!(r.top >= 0.0 && r.bottom <= 1080.0);
                }
            }
        }
    }

    #[test]
    fn label_goes_above_an_actions_bar_in_its_place() {
        // At the bottom of the monitor the actions bar is above the
        // selection.
        let sel = Rect::new(400, 950, 520, 1070);
        let bars = toolbar::toolbars(sel, MONITOR, 1.0, false);
        let r = label(sel, &[bars.tools.rect, bars.actions.rect]);
        assert_eq!((r.left, r.bottom), (400.0, bars.actions.rect.top - 8.0));
    }
}
