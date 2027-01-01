//! Histories asked of a meter's log that did not come: the strip says so instead of looking
//! as if nothing was logged, and they are asked for again, ever more seldom, until they
//! come, another link asks for everything anew or the log they were of is gone.

use super::strip::{SpanAsk, StripSource};
use crate::state::*;

/// What was asked for and did not come.
#[derive(Clone, Debug)]
pub(crate) struct Unread {
    of: StripSource,
    /// A span looked back at; `None`: the newest hours, rebuilt under the frames received.
    span: Option<SpanAsk>,
    why: String,
    /// Failures in a row.
    failures: u32,
    /// When to ask again (`now_s`); `None` while it is asked for.
    next_s: Option<f64>,
}

/// How long after its `n`th failure (from 1) a history is asked for again, s: soon for a
/// moment's trouble, at most a minute apart for a rig that stays slow.
fn ask_again_s(n: u32) -> f64 {
    f64::from(5u32 << n.saturating_sub(1).min(4)).min(60.0)
}

impl Unread {
    pub(super) fn meas(&self) -> MeasId {
        self.of.meas
    }

    pub(super) fn of(&self) -> StripSource {
        self.of
    }
}

impl LeqUi {
    fn unread_mut(&mut self, of: StripSource, span: bool) -> Option<&mut Unread> {
        let hit = |u: &&mut Unread| u.of == of && u.span.is_some() == span;
        self.unread.iter_mut().find(hit)
    }

    /// The rebuild (`span`: that span) of `of` did not come: `why`. Whether that is news.
    pub(super) fn read_failed(
        &mut self,
        of: StripSource,
        span: Option<SpanAsk>,
        why: &str,
        now_s: f64,
    ) -> bool {
        let failures = self
            .unread_mut(of, span.is_some())
            .map_or(1, |u| u.failures.saturating_add(1));
        self.read(of, span.is_some());
        self.unread.push(Unread {
            of,
            span,
            why: why.to_owned(),
            failures,
            next_s: Some(now_s + ask_again_s(failures)),
        });
        failures == 1
    }

    /// The rebuild (`span`: a span) of `of` came. Whether it had failed before.
    pub(super) fn read(&mut self, of: StripSource, span: bool) -> bool {
        let n = self.unread.len();
        self.unread
            .retain(|u| u.of != of || u.span.is_some() != span);
        self.unread.len() != n
    }

    /// Why the history of `of` under the frames received is missing, if it is.
    pub(super) fn rebuild_unread(&self, of: StripSource) -> Option<&str> {
        let u = self.unread.iter().find(|u| u.of == of && u.span.is_none());
        u.map(|u| u.why.as_str())
    }

    /// Why a span that would draw `need` of `of` is missing, if it was asked for.
    pub(super) fn span_unread(&self, of: StripSource, need: (f64, f64, u32)) -> Option<&str> {
        let hit = |u: &&Unread| u.span.is_some_and(|a| a.serves(of, need));
        self.unread.iter().find(hit).map(|u| u.why.as_str())
    }
}

impl AppState {
    /// Asks again for what is due of the histories that did not come. Whether a band
    /// window's is: [`AppState::want_band_history`] asks for that while a strip shows it.
    pub(in crate::state) fn retry_leq_reads(&mut self, out: &mut Vec<Request>) -> bool {
        if self.rig.leq.unread.is_empty() || self.rig.daemon().is_none() {
            return false;
        }
        let now = self.now_s;
        let due: Vec<(StripSource, bool)> = (self.rig.leq.unread.iter())
            .filter(|u| u.next_s.is_some_and(|at| now >= at))
            .map(|u| (u.of, u.span.is_some()))
            .collect();
        let mut bands = false;
        for (of, span) in due {
            if span {
                self.retry_span(of, out);
                continue;
            }
            if let Some(u) = self.rig.leq.unread_mut(of, false) {
                u.next_s = None;
            }
            match of.band {
                None => self.rig.ask_leq_rebuild(of.meas, out),
                Some(id) => {
                    self.rig.leq.ask_band_again(of.meas, id);
                    bands = true;
                }
            }
        }
        bands
    }

    /// Asks again for the span of `of` that did not come, if a strip on screen still needs
    /// it; once the fetch under way, one at a time, is answered.
    fn retry_span(&mut self, of: StripSource, out: &mut Vec<Request>) {
        if self.rig.leq.span_pending.is_some() {
            return;
        }
        let needs = |p: &PaneId| {
            self.strip_source(*p).is_some_and(|(s, _)| s == of)
                && self
                    .strip_need(*p, of)
                    .is_some_and(|need| self.rig.leq.span_unread(of, need).is_some())
        };
        let pane = self.own_visible_panes().into_iter().find(needs);
        if let Some(p) = pane {
            self.want_span(p, of, out);
        }
        if self.rig.leq.span_pending.is_none() {
            self.rig.leq.read(of, true);
        } else if let Some(u) = self.rig.leq.unread_mut(of, true) {
            u.next_s = None;
        }
    }

    /// The history of `of` is there after all: the strips looking back past it ask for
    /// their spans, which needed the log's extent it names.
    pub(super) fn want_spans_of(&mut self, of: StripSource, out: &mut Vec<Request>) {
        for p in self.own_visible_panes() {
            if self.strip_source(p).is_some_and(|(s, _)| s == of) {
                self.want_span(p, of, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_does_not_come_is_asked_for_ever_more_seldom() {
        let s: Vec<f64> = (1..=6).map(ask_again_s).collect();
        assert_eq!(s, [5.0, 10.0, 20.0, 40.0, 60.0, 60.0]);
    }
}
