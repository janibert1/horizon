//! Autoclicker and place rate: how many of one action a client does in a second of its own ticks.
//!
//! The count is of client ticks (ServerboundClientTickEndPacket), so a lagging connection that sends
//! a backlog at once is still counted by the ticks the client says it spent, and the timer check
//! (not this one) judges how fast those ticks came. A vanilla client attacks and uses items from its
//! key handler, which runs once a client tick, but it may handle several queued clicks in that tick,
//! so a human's burst is a few a tick for a moment: only a rate nobody keeps up for a second is flagged.

/// The number of an action in each of the last 20 client ticks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Window {
    slots: [u16; 20],
    head: usize,
}

impl Window {
    /// The action happened in the client tick being heard.
    pub fn event(&mut self) {
        self.slots[self.head] = self.slots[self.head].saturating_add(1);
    }

    /// The client tick ended: Some(how many in the last second) when that is more than `max` (0: never).
    /// The window starts again then, so a sustained rate is flagged each time the cap is passed again.
    pub fn tick_end(&mut self, max: u32) -> Option<u32> {
        let total: u32 = self.slots.iter().map(|&n| u32::from(n)).sum();
        let over = max > 0 && total > max;
        self.head = (self.head + 1) % self.slots.len();
        self.slots[self.head] = 0;
        if over {
            *self = Self::default();
            return Some(total);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(window: &mut Window, per_tick: u32, ticks: u32, max: u32) -> u32 {
        let mut flags = 0;
        for _ in 0..ticks {
            for _ in 0..per_tick {
                window.event();
            }
            flags += u32::from(window.tick_end(max).is_some());
        }
        flags
    }

    #[test]
    fn a_fast_human_is_not_flagged() {
        // 14 clicks a second, in bursts of two, for a minute.
        let mut w = Window::default();
        let mut flags = 0;
        for tick in 0..1200 {
            if tick % 3 == 0 {
                w.event();
                w.event();
            }
            flags += u32::from(w.tick_end(22).is_some());
        }
        assert_eq!(flags, 0);
        // One click every tick: 20 a second.
        assert_eq!(run(&mut Window::default(), 1, 1200, 22), 0);
    }

    #[test]
    fn a_sustained_rate_beyond_the_cap_is_flagged_again_and_again() {
        // Two a tick: 40 a second; flagged each time the window passes 22 (every 12 ticks), then it
        // starts again.
        let flags = run(&mut Window::default(), 2, 200, 22);
        assert_eq!(flags, 16);
        let mut w = Window::default();
        for _ in 0..30 {
            w.event();
        }
        assert_eq!(w.tick_end(22), Some(30));
        assert_eq!(w.tick_end(22), None);
    }

    #[test]
    fn a_burst_older_than_a_second_is_forgotten() {
        let mut w = Window::default();
        for _ in 0..20 {
            w.event();
        }
        assert_eq!(w.tick_end(22), None);
        for _ in 0..25 {
            assert_eq!(w.tick_end(22), None);
        }
        for _ in 0..20 {
            w.event();
        }
        assert_eq!(w.tick_end(22), None);
    }

    #[test]
    fn zero_turns_the_cap_off() {
        assert_eq!(run(&mut Window::default(), 50, 100, 0), 0);
    }
}
