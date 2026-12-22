//! The answers to this app's `meas.layout` calls: a reply, or the call never sent (a viewer
//! refuses it, or the measurement's edit chain dropped it).
//! A link that goes down or comes up answers none of them: the calls are forgotten.

use super::LayoutQueue;
use crate::conn::words::{asked, not_done, unconfirmed};
use crate::state::*;
use ac2_proto::model::PaneLayout;

impl AppState {
    /// A reply to a `meas.layout` call of this app's: `true` when it was one. Said only
    /// when the measurement got its first layout or the call failed: every pane edit
    /// answered aloud would bury what the edit itself said.
    /// The edit held behind the call goes now.
    pub(in crate::state) fn layout_reply(
        &mut self,
        what: &str,
        result: &Result<(), String>,
        out: &mut Vec<Request>,
    ) -> bool {
        self.layout_answered(what, result.as_ref().map(|_| ()).map_err(Some), out)
    }

    /// A `meas.layout` call of this app's that was not sent: answered as a refusal, with
    /// nothing said, as what dropped it says so once for every edit it dropped. `true`
    /// when it was one.
    pub(in crate::state) fn layout_unsent(&mut self, what: &str, out: &mut Vec<Request>) -> bool {
        self.layout_answered(what, Err(None), out)
    }

    fn layout_answered(
        &mut self,
        said: &str,
        result: Result<(), Option<&String>>,
        out: &mut Vec<Request>,
    ) -> bool {
        let what = asked(said);
        let Some(i) = self
            .rig
            .layout_queue
            .calls
            .iter()
            .position(|c| c.what == what && !c.answered)
        else {
            return false;
        };
        let meas = self.rig.layout_queue.calls[i].meas;
        match result {
            Ok(()) => {
                let c = &mut self.rig.layout_queue.calls[i];
                c.answered = true;
                let first = c.first;
                if c.applied {
                    self.rig.layout_queue.calls.remove(i);
                }
                if first {
                    self.toast(what);
                }
            }
            Err(e) => {
                self.rig.layout_queue.calls.remove(i);
                if let Some(e) = e {
                    self.fault(if unconfirmed(said) {
                        format!("{said}: {e}")
                    } else {
                        format!("{}: {e}", not_done(what))
                    });
                }
            }
        }
        if let Some(l) = self.rig.layout_queue.queued.remove(&meas) {
            self.send_layout(meas, l, false, out);
        }
        true
    }

    /// Layouts another link to the same daemon was storing ([`LayoutQueue::take_unstored`]),
    /// stored over this rig's link, which hears their replies: each sent now unless the
    /// daemon's copy is it already, or held behind this link's own call in flight.
    pub(in crate::state) fn store_over_this_link(
        &mut self,
        ls: Vec<(MeasId, PaneLayout)>,
        out: &mut Vec<Request>,
    ) {
        for (id, l) in ls {
            if self
                .rig
                .layout_queue
                .calls
                .iter()
                .any(|c| c.meas == id && !c.answered)
            {
                self.rig.layout_queue.queued.insert(id, l);
            } else {
                self.send_layout(id, l, false, out);
            }
        }
    }
}

impl LayoutQueue {
    /// The newest layout of each measurement not known stored (an edit held, else a call
    /// not answered), taken: the link they went on closes, and with it every reply.
    pub(in crate::state) fn take_unstored(&mut self) -> Vec<(MeasId, PaneLayout)> {
        let mut last: Vec<(MeasId, PaneLayout)> = Vec::new();
        for c in std::mem::take(&mut self.calls) {
            if c.answered {
                continue;
            }
            last.retain(|(m, _)| *m != c.meas);
            last.push((c.meas, c.layout));
        }
        for (m, l) in std::mem::take(&mut self.queued) {
            last.retain(|(id, _)| *id != m);
            last.push((m, l));
        }
        self.due = None;
        self.gesture = None;
        last
    }
}

impl RigState {
    /// The link went down or came up: no answer to an earlier call comes, and a gesture not
    /// yet at rest goes with the calls, unsent, its rest storing nothing. Its steps stay on
    /// this screen: the panes wait for their measurement by name while the link is down, so
    /// the daemon's copy the reconnect mirrors is no change to show over them. They are
    /// stored with the next edit of those panes at rest, which sends the layout whole.
    pub(in crate::state) fn forget_layout_calls(&mut self) {
        self.layout_queue.calls.clear();
        self.layout_queue.queued.clear();
        self.layout_queue.due = None;
        self.layout_queue.gesture = None;
    }
}
