//! The test daemon's generator stamps: revisions and leases as `Store::commit` gives them,
//! so the reducer's ordering by revision is exercised as against the real daemon.

use super::*;
use ac2_proto::samples::OneGen;

std::thread_local! {
    /// The test daemon's generator revisions and the lease of its last arm: one counter per
    /// test, so replies and mirrors made in any order are ordered as the daemon would stamp
    /// them.
    static GEN: std::cell::Cell<(u64, u64)> = const { std::cell::Cell::new((100, 0)) };
}

/// The next generator revision the test daemon stamps.
pub(super) fn gen_rev() -> Rev {
    GEN.with(|g| {
        let (r, l) = g.get();
        g.set((r + 1, l));
        Rev(r + 1)
    })
}

/// The lease the test daemon's last arm took.
pub(super) fn gen_lease() -> Option<Rev> {
    GEN.with(|g| Some(Rev(g.get().1)).filter(|l| l.0 > 0))
}

/// The generator of this client's lease as a reply has it, stamped now.
pub(super) fn gen_reply(settings: Option<GeneratorSettings>, firing: bool) -> Box<Generator> {
    let mut g = Generator {
        bin_lock: Vec::new(),
        rev: gen_rev(),
        leases: Vec::new(),
        generators: Vec::new(),
        detecting: false,
        limited: 0,
        ceiling: Dbfs(0.0),
        ceiling_not_stored: None,
        ceiling_bound: Dbfs(0.0),
        ceiling_bound_at_start: Dbfs(0.0),
        last_action: None,
    };
    g.set_owner(Some(ClientId("c1".into())));
    if let Some(l) = gen_lease() {
        g.set_lease(Some(l));
    }
    g.set_owner_local(true);
    g.set_armed(true);
    g.set_firing(firing);
    g.set_settings(settings);
    Box::new(g)
}

/// An arm's answer: a new lease, armed, its settings not said.
pub(super) fn armed_reply() -> Box<Generator> {
    let rev = gen_rev();
    GEN.with(|g| g.set((rev.0, rev.0)));
    gen_reply(None, false)
}

/// A change's or a fire's answer under the last arm's lease, its settings not said.
pub(super) fn taken() -> Box<Generator> {
    gen_reply(None, false)
}

/// `s` with its generator stamped as the daemon would: a new revision when what it plays
/// changed from `before`, and this client's lease while it holds it.
pub(super) fn stamp(before: &Generator, s: &mut State) {
    let g = &mut s.generator;
    let unstamped = g.owner().is_some_and(|o| o.0 == "c1") && g.lease_id() == Some(Rev(0));
    if let Some(l) = gen_lease().filter(|_| unstamped) {
        g.set_lease(Some(l));
    }
    let same = before.leases == g.leases
        && before.generators == g.generators
        && before.bin_lock == g.bin_lock;
    if !same {
        g.rev = gen_rev();
    }
}
