//! A value whose copies share one allocation until one of them is changed.

use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Weak};

/// `T` by value, cheap to copy: a stored trace's arrays are read by many and changed by
/// few, and every save takes a copy of all of them.
#[derive(Debug, Clone, PartialEq)]
pub struct Shared<T>(Arc<T>);

impl<T> From<T> for Shared<T> {
    fn from(v: T) -> Self {
        Self(Arc::new(v))
    }
}

impl<T> From<Box<T>> for Shared<T> {
    fn from(v: Box<T>) -> Self {
        Self(v.into())
    }
}

impl<T> Shared<T> {
    /// A mark to tell later whether a value is still this one, unchanged.
    pub(crate) fn seen(&self) -> Seen<T> {
        Seen(Arc::downgrade(&self.0))
    }
}

/// A [`Shared`] value seen before. Keeps nothing of the value alive but its allocation, so
/// no other value can take its address; and changing a value that was seen gives it a new
/// one ([`Arc::make_mut`]), whoever else holds it.
#[derive(Debug)]
pub(crate) struct Seen<T>(Weak<T>);

impl<T> Seen<T> {
    /// Whether `v` is the value seen, unchanged since.
    pub(crate) fn is(&self, v: &Shared<T>) -> bool {
        std::ptr::eq(self.0.as_ptr(), Arc::as_ptr(&v.0))
    }
}

impl<T> Deref for Shared<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

/// Changing a copy leaves the others as they were.
impl<T: Clone> DerefMut for Shared<T> {
    fn deref_mut(&mut self) -> &mut T {
        Arc::make_mut(&mut self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_share_until_one_changes() {
        let a = Shared::from(vec![1.0f32, 2.0]);
        let mut b = a.clone();
        assert_eq!(a.as_ptr(), b.as_ptr());
        b[0] = 3.0;
        assert_eq!((a[0], b[0]), (1.0, 3.0));
        assert_ne!(a.as_ptr(), b.as_ptr());
    }

    #[test]
    fn a_seen_value_is_known_until_it_changes() {
        let mut a = Shared::from(vec![1.0f32, 2.0]);
        let seen = a.seen();
        assert!(seen.is(&a) && seen.is(&a.clone()));
        assert!(!seen.is(&Shared::from(vec![1.0f32, 2.0])), "equal, another");
        // The only copy, changed in place.
        a[0] = 1.5;
        assert!(!seen.is(&a));
        let seen = a.seen();
        drop(a);
        assert!(seen.0.upgrade().is_none(), "the arrays are not kept");
        for _ in 0..100 {
            assert!(!seen.is(&Shared::from(vec![1.5f32, 2.0])));
        }
    }
}
