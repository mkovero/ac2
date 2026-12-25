//! Analysis windows and forward FFT plans, one of each length for the whole process: they
//! are constant, and analyzers of one length (every multi-resolution spectrum has the same
//! ladder) would otherwise each hold their own.
//!
//! Only building an analyzer comes here; what it got stays its own to read without a lock.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, LazyLock, Mutex, PoisonError, Weak};

use realfft::{RealFftPlanner, RealToComplex};

use crate::window::Window;

type Plan = dyn RealToComplex<f64>;
type Held<K, T> = LazyLock<Mutex<HashMap<K, Weak<T>>>>;

static WINDOWS: Held<(Window, usize), Vec<f64>> = LazyLock::new(Mutex::default);
static PLANS: Held<usize, Plan> = LazyLock::new(Mutex::default);

/// The table under `key`, built when nobody holds it. Held weakly, so the last analyzer of
/// a length takes its tables with it.
fn shared<K: Eq + Hash, T: ?Sized>(
    held: &Held<K, T>,
    key: K,
    build: impl FnOnce() -> Arc<T>,
) -> Arc<T> {
    // Nothing is left half-changed by a build that panicked: the map is written after it.
    let mut held = held.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(t) = held.get(&key).and_then(Weak::upgrade) {
        return t;
    }
    let t = build();
    held.retain(|_, w| w.strong_count() > 0);
    held.insert(key, Arc::downgrade(&t));
    t
}

/// [`Window::coefficients`].
pub(crate) fn window(shape: Window, n: usize) -> Arc<Vec<f64>> {
    shared(&WINDOWS, (shape, n), || Arc::new(shape.coefficients(n)))
}

/// The forward plan of `n` real samples.
pub(crate) fn plan(n: usize) -> Arc<Plan> {
    shared(&PLANS, n, || RealFftPlanner::new().plan_fft_forward(n))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lengths no other test uses: the tables are the process's.
    #[test]
    fn one_table_per_length_while_it_is_held() {
        let (a, b) = (window(Window::Hann, 1234), window(Window::Hann, 1234));
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(*a, Window::Hann.coefficients(1234));
        assert_ne!(*a, *window(Window::FlatTop, 1234));
        let (p, q) = (plan(1234), plan(1234));
        assert!(Arc::ptr_eq(&p, &q));
        assert_eq!(p.len(), 1234);
        let gone = Arc::downgrade(&a);
        drop((a, b));
        assert!(gone.upgrade().is_none());
    }
}
