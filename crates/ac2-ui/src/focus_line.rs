//! The focus of a list whose lines are rebuilt from the daemon's answers, kept on a line by
//! what the line is.
//!
//! An index would land on whatever line slid into its place when an answer adds or drops a
//! line above it, and Enter or Delete would then act on a line the operator never chose:
//! revoke another client, unpair another rig, delete another calibration.

/// The focused line of such a list (`L`: the list's line, carrying what it stands for).
#[derive(Clone, Debug, PartialEq)]
pub struct LineFocus<L> {
    /// `None`: the first line.
    line: Option<L>,
    /// The lines as of the last [`Self::settle`]: where the focused line stood, to find the
    /// line that takes its place when it goes.
    shown: Vec<L>,
    /// The lines as the list was last drawn: what the operator saw, and where a click lands.
    drawn: Vec<L>,
    /// The focus is on a line the operator has not seen focused: the focused line went since
    /// the list was last drawn and another took the focus, or a click moved it by row over
    /// lines that changed since they were drawn. A step from such a focus keeps it so.
    landed: bool,
}

impl<L> Default for LineFocus<L> {
    fn default() -> Self {
        Self {
            line: None,
            shown: Vec::new(),
            drawn: Vec::new(),
            landed: false,
        }
    }
}

impl<L: Clone + PartialEq> LineFocus<L> {
    /// Focused on `line`.
    pub fn on(line: L) -> Self {
        Self {
            line: Some(line),
            ..Self::default()
        }
    }

    /// Where the focused line is in `lines`; one that went, at the line that takes its place.
    pub fn index(&self, lines: &[L]) -> usize {
        let Some(line) = &self.line else {
            return 0;
        };
        lines
            .iter()
            .position(|l| l == line)
            .or_else(|| {
                let s = self.substitute(lines)?;
                lines.iter().position(|l| *l == s)
            })
            .unwrap_or(0)
    }

    /// The focused line among `lines`.
    pub fn focused(&self, lines: &[L]) -> Option<L> {
        lines.get(self.index(lines)).cloned()
    }

    /// Focuses `line` if `lines` list it.
    pub fn set(&mut self, lines: &[L], line: L) -> bool {
        let listed = lines.contains(&line);
        if listed {
            self.line = Some(line);
            self.landed = false;
        }
        listed
    }

    /// Focuses the `i`th of `lines` (a click on a row). The click is aimed at the rows as the
    /// last pass drew them, while its index is dispatched against the lines after this pass's
    /// answers: over lines changed since they were drawn the `i`th may be a line the operator
    /// never saw in that row, so the focus moves but is [`Self::landed`] until the next draw.
    pub fn set_row(&mut self, lines: &[L], i: usize) {
        if lines != self.drawn.as_slice() {
            self.landed = true;
        }
        self.place(lines, i);
    }

    /// Focuses the `i`th of `lines`; a focus not yet seen stays so until drawn.
    fn place(&mut self, lines: &[L], i: usize) {
        if let Some(l) = lines.get(i) {
            self.line = Some(l.clone());
        }
    }

    /// Moves the focus `d` lines: around the ends with `wrap`, else stopping at them.
    pub fn step(&mut self, lines: &[L], d: i32, wrap: bool) {
        let n = lines.len() as i64;
        if n == 0 {
            return;
        }
        let to = self.index(lines) as i64 + i64::from(d);
        let to = if wrap {
            to.rem_euclid(n)
        } else {
            to.clamp(0, n - 1)
        };
        self.place(lines, to as usize);
    }

    /// The line that takes the place of a focused line that went from `lines`: the next one
    /// below it that is still listed, else the nearest above, else the first.
    fn substitute(&self, lines: &[L]) -> Option<L> {
        let line = self.line.as_ref()?;
        let kept = |l: &&L| lines.contains(l);
        self.shown
            .iter()
            .position(|l| l == line)
            .and_then(|at| {
                let below = self.shown[at + 1..].iter().find(kept);
                below.or_else(|| self.shown[..at].iter().rev().find(kept))
            })
            .or(lines.first())
            .cloned()
    }

    /// Follows `lines` after each message: a focused line that went hands the focus to the
    /// line in its place, [`Self::landed`]. `drawn`: the frame tick, which comes after the
    /// previous pass drew the list, so the operator has seen where the focus is.
    pub fn settle(&mut self, lines: Vec<L>, drawn: bool) {
        if drawn {
            self.landed = false;
            self.drawn.clone_from(&lines);
        }
        if lines == self.shown {
            return;
        }
        if let Some(line) = &self.line
            && !lines.contains(line)
            && let Some(l) = self.substitute(&lines)
        {
            self.line = Some(l);
            self.landed = true;
        }
        self.shown = lines;
    }

    /// The focus is on a line the operator has not seen focused (the focused line went, or a
    /// click moved the focus over lines that changed since they were drawn): an
    /// action now would act on a line the operator did not choose, so the list's actions
    /// wait for the next pass. Within one pass the keys and clicks come after the daemon's
    /// answers (the app pumps the links, then reads the keys, then draws and dispatches the
    /// click), so a key or click on a line as drawn would otherwise reach another.
    pub fn landed(&self) -> bool {
        self.landed
    }
}

/// What an action key says when the line it was pressed on went in the same pass.
pub const LINE_WENT: &str = "The lines changed with the rig's answer: ▸ moved to the line shown; press again to act \
     on it";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gone_line_hands_the_focus_below_else_above() {
        let mut f = LineFocus::on('c');
        f.settle(vec!['a', 'b', 'c', 'd', 'e'], true);
        f.settle(vec!['a', 'b', 'e'], false);
        assert_eq!(f.focused(&['a', 'b', 'e']), Some('e'));
        assert!(f.landed());
        f.settle(vec!['a', 'b'], true);
        assert_eq!(
            f.focused(&['a', 'b']),
            Some('b'),
            "the last went: the one above"
        );
        assert!(
            f.landed(),
            "a change in the tick's own pass is not drawn yet"
        );
        f.settle(vec!['x', 'a', 'b'], true);
        assert!(!f.landed());
        assert_eq!(
            f.index(&['x', 'a', 'b']),
            2,
            "a line above: the focus stays on b"
        );
    }

    /// A step from a focus not yet seen, or a click on lines changed since the draw, leaves
    /// the focus unseen until the next draw; a click on the lines as drawn is seen.
    #[test]
    fn a_focus_moved_over_undrawn_lines_stays_unseen_until_drawn() {
        let mut f = LineFocus::on('b');
        f.settle(vec!['a', 'b', 'c'], true);
        f.settle(vec!['a', 'c'], false);
        f.step(&['a', 'c'], -1, false);
        assert!(f.landed(), "stepped from a focus not drawn");
        f.settle(vec!['a', 'c'], true);
        f.set_row(&['a', 'c'], 1);
        assert!(!f.landed(), "clicked as drawn");
        f.settle(vec!['x', 'a', 'c'], false);
        f.set_row(&['x', 'a', 'c'], 1);
        assert_eq!(f.focused(&['x', 'a', 'c']), Some('a'));
        assert!(f.landed(), "clicked on lines shifted since the draw");
        f.settle(vec!['x', 'a', 'c'], true);
        assert!(!f.landed());
    }
}
