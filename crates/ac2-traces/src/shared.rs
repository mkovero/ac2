//! A value whose copies share one allocation until one of them is changed.

use std::ops::{Deref, DerefMut};
use std::sync::Arc;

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
}
