//! The readings of a stream's meter parts put together as one meter's.

use super::Readings;

impl Readings {
    /// The readings of the parts of one stream's meters
    /// ([`Programme::part`](super::Programme::part)), given in the order of their input
    /// ranges, as the one meter over every input reads them: the inputs in order, the
    /// pairs and sources in the stream's order.
    pub(crate) fn merge(parts: impl IntoIterator<Item = Readings>) -> Option<Readings> {
        let mut parts = parts.into_iter();
        let mut out = parts.next()?;
        for r in parts {
            out.ppm.extend(r.ppm);
            out.reads.extend(r.reads);
            out.faces.extend(r.faces);
            out.true_peak.extend(r.true_peak);
            out.max.extend(r.max);
            out.overs.extend(r.overs);
            out.pairs.extend(r.pairs);
            out.pair_levels.extend(r.pair_levels);
            out.pair_order.extend(r.pair_order);
            out.sources.extend(r.sources);
            out.loudness.extend(r.loudness);
            out.source_order.extend(r.source_order);
            if let (Some(g), Some(h)) = (&mut out.gonio, r.gonio) {
                g.pairs.extend(h.pairs);
            }
        }
        let by = |order: &[usize]| {
            let mut ix: Vec<usize> = (0..order.len()).collect();
            ix.sort_by_key(|&i| order[i]);
            ix
        };
        let pairs = by(&out.pair_order);
        reorder(&mut out.pairs, &pairs);
        reorder(&mut out.pair_levels, &pairs);
        reorder(&mut out.pair_order, &pairs);
        if let Some(g) = &mut out.gonio {
            reorder(&mut g.pairs, &pairs);
        }
        let sources = by(&out.source_order);
        reorder(&mut out.sources, &sources);
        reorder(&mut out.loudness, &sources);
        reorder(&mut out.source_order, &sources);
        Some(out)
    }
}

/// `v` in the order `ix` gives by index.
fn reorder<T>(v: &mut Vec<T>, ix: &[usize]) {
    if v.len() != ix.len() {
        return;
    }
    let mut slots: Vec<Option<T>> = v.drain(..).map(Some).collect();
    v.extend(ix.iter().filter_map(|&i| slots[i].take()));
}
