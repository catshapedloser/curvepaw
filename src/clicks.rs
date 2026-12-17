//! Keeps watch over the mouse buttons. If Windows thinks one is held after the
//! mouse said it was let go, or a release never came, that is written down with
//! what else was going on. It only looks. It never presses or releases anything.

/// Nobody lets go and presses again this fast. A worn switch does, by itself.
const BOUNCE_MS: f64 = 25.0;
/// Windows may lag a little behind the mouse. Longer than this is a fault.
const LATE_MS: f64 = 150.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fault {
    /// The mouse said it was let go, and Windows still has it held.
    Stuck,
    /// It went down twice with no release in between.
    Lost,
    /// It let go and pressed again faster than a finger can.
    Bounce,
}

impl Fault {
    pub fn name(self) -> &'static str {
        match self {
            Fault::Stuck => "stayed held in Windows",
            Fault::Lost => "release never came from the mouse",
            Fault::Bounce => "let go and pressed again by itself (worn switch)",
        }
    }
}

#[derive(Default)]
pub struct Buttons {
    state: [Button; 5],
}

#[derive(Clone, Copy, Default)]
struct Button {
    held: bool,
    /// Between these two times it last changed. Packets wait for this app to
    /// pick them up, so the moment itself isn't known.
    from: f64,
    to: f64,
    /// Times Windows was asked about this release, and still had it held.
    asked: u8,
    done: bool,
}

impl Buttons {
    /// A packet from the mouse that came in between two moments.
    pub fn packet(&mut self, (from, to): (f64, f64), button: usize, down: bool, up: bool) -> Option<Fault> {
        let s = &mut self.state[button];
        let fault = if down && !up && s.held {
            Some(Fault::Lost)
        } else if down && !up && s.to > 0.0 && to - s.from < BOUNCE_MS {
            // Even at the longest the gap can have been.
            Some(Fault::Bounce)
        } else {
            None
        };
        if down || up {
            *s = Button { held: !up, from, to, asked: 0, done: false };
        }
        fault
    }

    /// Compares with what Windows thinks. `held` is asked only when it matters.
    pub fn compare(&mut self, t: f64, held: impl Fn(usize) -> bool) -> Option<(usize, Fault)> {
        for (i, s) in self.state.iter_mut().enumerate() {
            if s.held || s.done || s.to <= 0.0 || t - s.to <= LATE_MS {
                continue;
            }
            if !held(i) {
                s.done = true;
                continue;
            }
            // Once may be a new press this app hasn't picked up yet.
            s.asked += 1;
            if s.asked == 2 {
                s.done = true;
                return Some((i, Fault::Stuck));
            }
        }
        None
    }

    /// A release that hasn't been compared yet.
    pub fn waiting(&self) -> bool {
        self.state.iter().any(|s| !s.held && !s.done && s.to > 0.0)
    }
}

pub const NAMES: [&str; 5] = ["left", "right", "middle", "back", "front"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_button_left_held_is_a_fault() {
        let mut b = Buttons::default();
        let at = |t: f64| (t - 2.0, t);
        assert_eq!(b.packet(at(10.0), 0, true, false), None);
        assert!(!b.waiting() && b.compare(900.0, |_| true).is_none());
        assert_eq!(b.packet(at(1000.0), 0, false, true), None);
        assert!(b.waiting() && b.compare(1050.0, |_| true).is_none());
        assert_eq!(b.compare(1200.0, |i| i == 0), None);
        assert_eq!(b.compare(1260.0, |i| i == 0), Some((0, Fault::Stuck)));
        // Once each, and not when Windows agrees.
        assert!(!b.waiting() && b.compare(1300.0, |_| true).is_none());
        b.packet(at(2000.0), 1, true, false);
        b.packet(at(2100.0), 1, false, true);
        assert!(b.compare(2300.0, |_| false).is_none() && !b.waiting());
        // A new press that Windows knew about first.
        b.packet(at(2500.0), 1, true, false);
        b.packet(at(2600.0), 1, false, true);
        assert!(b.compare(2800.0, |_| true).is_none());
        assert_eq!(b.packet(at(2802.0), 1, true, false), None);
        assert!(b.compare(2860.0, |_| true).is_none());
        // Pressed twice without a release between.
        assert_eq!(b.packet(at(3200.0), 1, true, false), Some(Fault::Lost));
        // A very quick click in one packet is fine.
        assert_eq!(b.packet(at(4000.0), 2, true, true), None);
        assert_eq!(b.packet(at(4100.0), 2, true, true), None);
    }

    #[test]
    fn a_worn_switch_is_told_from_a_late_look() {
        let mut b = Buttons::default();
        b.packet((3498.0, 3500.0), 3, true, false);
        b.packet((3598.0, 3600.0), 3, false, true);
        assert_eq!(b.packet((3606.0, 3608.0), 3, true, false), Some(Fault::Bounce));
        b.packet((3698.0, 3700.0), 3, false, true);
        assert_eq!(b.packet((3788.0, 3790.0), 3, true, false), None);
        // Two quick shots, both picked up 80 ms late.
        assert_eq!(b.packet((3800.0, 3880.0), 3, false, true), None);
        assert_eq!(b.packet((3800.0, 3880.0), 3, true, false), None);
    }
}
