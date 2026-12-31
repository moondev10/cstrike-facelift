//! The many small pieces of a frame's work (the effects of a firefight) run by a few threads
//! beside the one that asks.

use std::sync::{Mutex, OnceLock, PoisonError};

/// How many threads help.
const HELP: usize = 3;
/// Fewer pieces are run sooner where they are.
const FEW: usize = 8;

/// `run` on each of `items`, all done as it returns.
pub fn each<T: Send>(items: &mut [T], run: impl Fn(&mut T) + Sync) {
    static HELPERS: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
    let start = || {
        let named = |k: usize| format!("cs2 effects {k}");
        rayon::ThreadPoolBuilder::new().num_threads(HELP).thread_name(named).build().map_err(|e| log::warn!("CS2 effects: no threads: {e}")).ok()
    };
    let helpers = if items.len() < FEW { None } else { HELPERS.get_or_init(start).as_ref() };
    let Some(helpers) = helpers else { return items.iter_mut().for_each(run) };
    let left = Mutex::new(items.iter_mut());
    let work = || {
        loop {
            let next = left.lock().unwrap_or_else(PoisonError::into_inner).next();
            let Some(item) = next else { return };
            run(item);
        }
    };
    helpers.in_place_scope(|s| {
        for _ in 0..HELP {
            s.spawn(|_| work());
        }
        work();
    });
}

/// What `run` makes of each of `items`, in their order.
pub(crate) fn map<T: Sync, R: Send>(items: &[T], run: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let mut made: Vec<(&T, Option<R>)> = items.iter().map(|item| (item, None)).collect();
    each(&mut made, |(item, out)| *out = Some(run(item)));
    made.into_iter().filter_map(|(_, out)| out).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_piece_is_run_once_and_what_they_make_keeps_their_order() {
        for n in [0, 3, 1000] {
            let mut runs = vec![0; n];
            each(&mut runs, |r| *r += 1);
            assert!(runs.iter().all(|&r| r == 1), "{n} pieces");
            let items: Vec<usize> = (0..n).collect();
            assert_eq!(map(&items, |k| k * 2), items.iter().map(|k| k * 2).collect::<Vec<_>>());
        }
    }
}
