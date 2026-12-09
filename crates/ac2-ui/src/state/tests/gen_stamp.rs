//! The test daemon's generator stamps: revisions and leases as `Store::commit` gives them,
//! so the reducer's ordering by revision is exercised as against the real daemon.

use super::*;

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
        last_action: None,
    };
    let lease = gen_lease().unwrap_or(Rev(0));
    g.leases = vec![LeaseInfo {
        local: true,
        ..held_by(lease, "c1")
    }];
    g.generators = vec![adhoc(lease, settings.as_ref(), true, firing)];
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
    let unstamped = g
        .leases
        .iter_mut()
        .find(|l| l.client.0 == "c1" && l.lease == Rev(0));
    if let (Some(held), Some(l)) = (unstamped, gen_lease()) {
        held.lease = l;
        for s in &mut g.generators {
            if s.key == (GenKey::Adhoc { lease: Rev(0) }) {
                s.key = GenKey::Adhoc { lease: l };
            }
        }
    }
    let same = before.leases == g.leases
        && before.generators == g.generators
        && before.bin_lock == g.bin_lock;
    if !same {
        g.rev = gen_rev();
    }
}

/// Lease `lease` held by `client` from another host. `Rev(0)` is a lease no daemon names:
/// a test's own when the daemon's stamp does not matter.
pub(super) fn held_by(lease: Rev, client: &str) -> LeaseInfo {
    LeaseInfo {
        lease,
        client: ClientId(client.into()),
        local: false,
    }
}

/// The ad-hoc generator of lease `lease`: playing what `settings` say on every output they
/// name at its level (not said: none), `armed` and `firing` as given.
pub(super) fn adhoc(
    lease: Rev,
    settings: Option<&GeneratorSettings>,
    armed: bool,
    firing: bool,
) -> GenState {
    GenState {
        key: GenKey::Adhoc { lease },
        kind: GenKind::Live {
            spec: settings.map(StimSpec::of),
        },
        outputs: settings
            .map(|m| m.outputs.iter().copied().map(Route::unity).collect())
            .unwrap_or_default(),
        played: None,
        armed,
        firing,
    }
}

/// Measurement `meas`'s run at `level` on `outputs`, `armed` and `firing` as given.
pub(super) fn run_gen(
    meas: MeasId,
    level: Dbfs,
    outputs: &[u16],
    armed: bool,
    firing: bool,
) -> GenState {
    GenState {
        key: GenKey::Meas { meas },
        kind: GenKind::Run { level },
        outputs: outputs.iter().copied().map(Route::unity).collect(),
        played: None,
        armed,
        firing,
    }
}

/// This client's ad-hoc generator in `g`: the one under its last arm's lease.
pub(super) fn mine_mut(g: &mut Generator) -> &mut GenState {
    let lease = gen_lease().unwrap_or(Rev(0));
    g.generators
        .iter_mut()
        .find(|s| s.key == GenKey::Adhoc { lease })
        .expect("this client's generator")
}
