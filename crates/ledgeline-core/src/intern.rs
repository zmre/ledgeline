//! Shared spellings for account and commodity names.
//!
//! A 100k-transaction journal names a few hundred accounts and a handful of
//! commodities, yet every posting carried its own heap copy of each. While an
//! [`InternScope`] is open on a thread, [`intern`] hands out one shared
//! [`Arc<str>`] per distinct spelling, so every `assets:bank` posting points at
//! the same allocation and cloning a name (into a report map, a view row, a
//! holdings key) is a reference-count bump instead of a copy.
//!
//! The pool is per thread and per scope, not process-wide: it lives exactly as
//! long as one parse (see `parse::Ctx`), so a long-running server never
//! accumulates names from journals it has since closed. Outside a scope,
//! [`intern`] simply allocates, which keeps every constructor usable anywhere.

use rustc_hash::FxHashSet;
use std::cell::RefCell;
use std::marker::PhantomData;
use std::sync::Arc;

thread_local! {
    static POOL: RefCell<Option<FxHashSet<Arc<str>>>> = const { RefCell::new(None) };
}

/// The shared spelling of `name`: the pooled one while an [`InternScope`] is
/// open on this thread, else a fresh allocation.
pub(crate) fn intern(name: &str) -> Arc<str> {
    POOL.with_borrow_mut(|pool| match pool {
        Some(pool) => match pool.get(name) {
            Some(shared) => Arc::clone(shared),
            None => {
                let shared: Arc<str> = Arc::from(name);
                pool.insert(Arc::clone(&shared));
                shared
            }
        },
        None => Arc::from(name),
    })
}

/// Opens this thread's name pool until dropped. Nested scopes (an include, a
/// projection scenario parsed inside a load) share the outermost one's pool;
/// only the outermost drop discards it.
///
/// `!Send`: the pool is thread-local, so the guard must drop on the thread
/// that opened it.
#[must_use = "the pool closes as soon as the scope is dropped"]
pub(crate) struct InternScope {
    owns_pool: bool,
    _not_send: PhantomData<*const ()>,
}

impl InternScope {
    pub(crate) fn open() -> Self {
        let owns_pool = POOL.with_borrow_mut(|pool| {
            let opening = pool.is_none();
            if opening {
                *pool = Some(FxHashSet::default());
            }
            opening
        });
        Self {
            owns_pool,
            _not_send: PhantomData,
        }
    }
}

impl Drop for InternScope {
    fn drop(&mut self) {
        if self.owns_pool {
            POOL.with_borrow_mut(|pool| *pool = None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_within_a_scope_only() {
        let outside = (intern("assets:bank"), intern("assets:bank"));
        assert!(!Arc::ptr_eq(&outside.0, &outside.1));
        let scope = InternScope::open();
        let first = intern("assets:bank");
        {
            let _nested = InternScope::open();
            assert!(Arc::ptr_eq(&first, &intern("assets:bank")));
        }
        // The nested scope did not close the outer pool.
        assert!(Arc::ptr_eq(&first, &intern("assets:bank")));
        assert!(!Arc::ptr_eq(&first, &intern("assets:cash")));
        drop(scope);
        assert!(!Arc::ptr_eq(&first, &intern("assets:bank")));
        assert_eq!(&*first, "assets:bank");
    }
}
