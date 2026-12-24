//! Spreading work over the available cores.

use std::num::NonZero;
use std::sync::atomic::{AtomicUsize, Ordering};

pub(crate) fn cores() -> usize {
    std::thread::available_parallelism().map_or(1, NonZero::get)
}

/// Calls `work` for each item, in no particular order, and returns the results
/// in the order of the items. An item whose work panicked has none.
///
/// Each thread takes the next item when it is done with the last, because some
/// images take a hundred times longer than others.
pub(crate) fn map<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<Option<R>> {
    let next = AtomicUsize::new(0);
    let mut results: Vec<Option<R>> = items.iter().map(|_| None).collect();
    let run = || {
        let mut done = Vec::new();
        while let Some((i, item)) = {
            let i = next.fetch_add(1, Ordering::Relaxed);
            items.get(i).map(|item| (i, item))
        } {
            let work = std::panic::AssertUnwindSafe(|| work(item));
            done.push((i, std::panic::catch_unwind(work).ok()));
        }
        done
    };
    std::thread::scope(|scope| {
        let threads: Vec<_> = (1..cores().min(items.len()))
            .map(|_| scope.spawn(run))
            .collect();
        let mut done = run();
        for thread in threads {
            done.extend(thread.join().unwrap_or_default());
        }
        for (i, result) in done {
            results[i] = result;
        }
    });
    results
}

#[cfg(test)]
mod tests {
    #[test]
    fn keeps_the_order_and_survives_a_panic() {
        let items: Vec<u32> = (0..100).collect();
        let results = super::map(&items, |n| {
            assert_ne!(*n, 50, "expected by the test");
            n * 2
        });
        for (n, result) in results.into_iter().enumerate() {
            assert_eq!(result, (n != 50).then_some(n as u32 * 2));
        }
    }
}
