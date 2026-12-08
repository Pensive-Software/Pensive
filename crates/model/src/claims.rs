//! Claims that controls on screen hold on the failures they'd show, so a failure one of them
//! shows doesn't also toast.
//!
//! A claim says someone is looking at the control. One the user can come back to later, such as
//! a Git button or a title bar, claims while it's drawn in the active window, from one frame to
//! the next. A control whose call answers at once, such as creating a file or opening
//! `settings.toml`, may instead claim until the call answers, for as long as it's there: the
//! user clicked it a moment ago and is still looking at that window.

use std::{
    cell::RefCell,
    collections::HashMap,
    hash::Hash,
    rc::{Rc, Weak},
};

/// How many claims are held on each `K`, such as a kind of Git work in a worktree. A
/// [`crate::Failure`] made with one is held without a toast while a claim on its key is held.
pub struct Claims<K = ()>(Rc<RefCell<HashMap<K, usize>>>);

impl<K> Clone for Claims<K> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<K> Default for Claims<K> {
    fn default() -> Self {
        Self(Rc::default())
    }
}

impl<K: Eq + Hash + Clone + 'static> Claims<K> {
    /// A claim on `key`, held until it's dropped.
    pub fn claim(&self, key: K) -> Claim {
        *self.0.borrow_mut().entry(key.clone()).or_default() += 1;
        let counts = Rc::downgrade(&self.0);
        Claim(Some(Box::new(move || release(&counts, &key))))
    }

    pub fn claimed(&self, key: &K) -> bool {
        self.0.borrow().contains_key(key)
    }
}

fn release<K: Eq + Hash>(counts: &Weak<RefCell<HashMap<K, usize>>>, key: &K) {
    let Some(counts) = counts.upgrade() else {
        return;
    };
    let mut counts = counts.borrow_mut();
    if let Some(count) = counts.get_mut(key) {
        *count -= 1;
        if *count == 0 {
            counts.remove(key);
        }
    }
}

/// One control's claim on the failures it shows, held while it's on screen.
pub struct Claim(Option<Box<dyn FnOnce()>>);

impl Drop for Claim {
    fn drop(&mut self) {
        if let Some(release) = self.0.take() {
            release();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_claimed_until_its_last_claim_drops() {
        let claims = Claims::default();
        let first = claims.claim("push");
        let second = claims.claim("push");
        assert!(claims.claimed(&"push"));
        assert!(!claims.claimed(&"pull"));
        drop(first);
        assert!(claims.claimed(&"push"));
        drop(second);
        assert!(!claims.claimed(&"push"));
    }
}
