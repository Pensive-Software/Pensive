//! Counters for work where only the latest request may land its result.

use std::{fmt, marker::PhantomData};

/// Hands out a [`Ticket`] for each request. A result whose ticket is no longer current was
/// overtaken by a newer request. `Tag` names what it counts, so tickets from different
/// counters can't be compared.
pub(crate) struct Generation<Tag> {
    current: usize,
    tag: PhantomData<fn() -> Tag>,
}

pub struct Ticket<Tag> {
    number: usize,
    tag: PhantomData<fn() -> Tag>,
}

impl<Tag> Generation<Tag> {
    /// Overtakes every ticket handed out before, and returns the new current one.
    pub(crate) fn advance(&mut self) -> Ticket<Tag> {
        self.current = self.current.checked_add(1).expect("generation exhausted");
        self.current()
    }

    pub(crate) fn current(&self) -> Ticket<Tag> {
        Ticket {
            number: self.current,
            tag: PhantomData,
        }
    }
}

impl<Tag> Default for Generation<Tag> {
    fn default() -> Self {
        Self {
            current: 0,
            tag: PhantomData,
        }
    }
}

// Derives would require `Tag` to implement these too.
impl<Tag> Clone for Ticket<Tag> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Tag> Copy for Ticket<Tag> {}

impl<Tag> PartialEq for Ticket<Tag> {
    fn eq(&self, other: &Self) -> bool {
        self.number == other.number
    }
}

impl<Tag> Eq for Ticket<Tag> {}

impl<Tag> fmt::Debug for Ticket<Tag> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Ticket").field(&self.number).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ticket_stays_current_until_the_generation_advances() {
        let mut generation = Generation::<()>::default();
        let first = generation.advance();
        assert_eq!(generation.current(), first);
        let second = generation.advance();
        assert_ne!(generation.current(), first);
        assert_eq!(generation.current(), second);
    }
}
