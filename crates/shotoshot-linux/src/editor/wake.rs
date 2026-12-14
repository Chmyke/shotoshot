//! ROLE: When the editor's event loop wakes by itself: at the next deadline (hover-hint
//! delay, a fade or toolbar frame, a caret blink, the placing limit), never in a loop.
//! OWNER: `Editor::about_to_wait`, once per turn of the loop.
//! INVARIANTS: A frame is asked for only once a deadline has passed; until then the loop
//! sleeps (`ControlFlow::WaitUntil`), or waits for input when nothing is due.
use std::time::Instant;

/// What the loop does before it sleeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Wake {
    /// Ask for a frame now: the deadline slept for has come.
    pub redraw: bool,
    /// The next deadline to wake at; `None` sleeps until input.
    pub until: Option<Instant>,
}

/// The wake after a turn at `now`: `slept_for` is the deadline the loop last slept until,
/// `due` every deadline known now (an animation's next frame, a blink, the placing limit).
pub(super) fn wake(now: Instant, slept_for: Option<Instant>, due: &[Option<Instant>]) -> Wake {
    let passed = |at: Option<Instant>| at.is_some_and(|at| at <= now);
    // A deadline still ahead is kept: input every few milliseconds must not push an
    // animation's next frame further each time.
    let ahead = slept_for.filter(|at| *at > now);
    let next = due.iter().flatten().copied().chain(ahead).min();
    let redraw = passed(slept_for) || passed(next);
    // A deadline already past is served by this frame; the frame schedules what follows.
    let until = next.filter(|at| *at > now);
    Wake { redraw, until }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_pending_hint_sleeps_until_its_delay_instead_of_painting_in_a_loop() {
        let now = Instant::now();
        let hint = Some(now + ms(250));
        let w = wake(now, None, &[hint, None, None]);
        assert_eq!(
            w,
            Wake {
                redraw: false,
                until: hint
            }
        );
        // Every turn before the delay sleeps on: no frame at all while waiting.
        for later in [10, 100, 249] {
            let w = wake(now + ms(later), hint, &[hint]);
            assert!(!w.redraw, "{later} ms");
            assert_eq!(w.until, hint);
        }
        // At the delay the hint is painted, even when nothing more is due after it.
        let w = wake(now + ms(250), hint, &[None]);
        assert_eq!(
            w,
            Wake {
                redraw: true,
                until: None
            }
        );
    }

    #[test]
    fn a_fade_or_toolbar_motion_paints_at_its_frame_rate() {
        let now = Instant::now();
        let frame = now + ms(16);
        let w = wake(now, None, &[Some(frame)]);
        assert_eq!(w.until, Some(frame));
        assert!(!w.redraw);
        // Woken at the frame: one paint, then sleep to the next one the paint scheduled.
        let at = now + ms(16);
        let w = wake(at, Some(frame), &[Some(at + ms(16))]);
        assert!(w.redraw);
        assert_eq!(w.until, Some(at + ms(16)));
    }

    #[test]
    fn input_between_frames_does_not_push_the_next_frame_back() {
        let now = Instant::now();
        let frame = now + ms(16);
        // Pointer events at 5 ms intervals each ask again for "16 ms from now".
        let mut slept = Some(frame);
        for t in [5, 10, 15] {
            let at = now + ms(t);
            let w = wake(at, slept, &[Some(at + ms(16))]);
            assert!(!w.redraw);
            assert_eq!(w.until, Some(frame), "{t} ms");
            slept = w.until;
        }
        assert!(wake(now + ms(16), slept, &[Some(now + ms(32))]).redraw);
    }

    #[test]
    fn the_earliest_deadline_wins_and_nothing_due_waits_for_input() {
        let now = Instant::now();
        let (caret, hint, placing) = (now + ms(500), now + ms(120), now + ms(1000));
        let w = wake(now, None, &[Some(caret), Some(hint), Some(placing)]);
        assert_eq!(w.until, Some(hint));
        assert_eq!(
            wake(now, None, &[None, None]),
            Wake {
                redraw: false,
                until: None
            }
        );
        // A deadline already past asks for a frame at once.
        let w = wake(now, None, &[Some(now)]);
        assert!(w.redraw);
        assert_eq!(w.until, None);
    }
}
