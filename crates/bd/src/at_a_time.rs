//! Work on several titles, or (M6.1097) on several clips of one, at a time.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};

use crate::{BdError, invalid};

/// What a worker tells the calling thread.
enum Message<P, R> {
    Progress(usize, P),
    Done(usize, Result<R, BdError>),
}

/// Does `work` on each of `items`, `workers` at a time, taken in `order` (their numbers), and returns what came of them, in
/// the items' order. What `work` tells of its progress goes to `progress` on this thread, with the item's number.
///
/// # Errors
///
/// The first failure there is. No further item is begun then, and the transcodes of those that are stop at their next picture.
pub(crate) fn each<T: Sync, P: Send, R: Send>(
    (items, order): (&[T], &[usize]),
    workers: usize,
    work: &(dyn Fn(&T, &mut dyn FnMut(P)) -> Result<R, BdError> + Sync),
    progress: &mut dyn FnMut(usize, P),
) -> Result<Vec<R>, BdError> {
    let mut results: Vec<Option<R>> = items.iter().map(|_| None).collect();
    let workers = workers.min(order.len());
    if workers <= 1 {
        for index in order {
            if let Some((item, slot)) = items.get(*index).zip(results.get_mut(*index)) {
                *slot = Some(work(item, &mut |told| progress(*index, told))?);
            }
        }
        return all(results);
    }
    let next = AtomicUsize::new(0);
    let given_up = Arc::new(AtomicBool::new(false));
    let (sender, receiver) = mpsc::channel::<Message<P, R>>();
    let mut failure = None;
    std::thread::scope(|scope| {
        for _ in 0..workers {
            let (sender, given_up) = (sender.clone(), Arc::clone(&given_up));
            let next = &next;
            let _ = scope.spawn(move || {
                disccraft_transcode::unless(&given_up, || {
                    while !given_up.load(Ordering::Relaxed) {
                        let index = order.get(next.fetch_add(1, Ordering::Relaxed)).copied();
                        let Some((index, item)) = index.and_then(|at| Some((at, items.get(at)?)))
                        else {
                            break;
                        };
                        let result = work(item, &mut |told| {
                            let _ = sender.send(Message::Progress(index, told));
                        });
                        let failed = result.is_err();
                        // (Said before the others give up: the first failure is the one that is told.)
                        if sender.send(Message::Done(index, result)).is_err() || failed {
                            given_up.store(true, Ordering::Relaxed);
                        }
                    }
                });
            });
        }
        drop(sender);
        for message in receiver {
            match message {
                Message::Progress(index, told) => progress(index, told),
                Message::Done(index, Ok(made)) => {
                    if let Some(slot) = results.get_mut(index) {
                        *slot = Some(made);
                    }
                }
                Message::Done(_, Err(error)) => failure = failure.take().or(Some(error)),
            }
            // (Those that this one is one of gave up.)
            if disccraft_transcode::stop_requested() {
                given_up.store(true, Ordering::Relaxed);
            }
        }
    });
    failure.map_or_else(|| all(results), Err)
}

/// All of `results`.
fn all<R>(results: Vec<Option<R>>) -> Result<Vec<R>, BdError> {
    results
        .into_iter()
        .collect::<Option<Vec<R>>>()
        .ok_or_else(|| invalid("a title was not made"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

    use super::*;
    use std::time::Duration;

    #[test]
    fn what_is_made_comes_in_the_items_order() {
        let items: Vec<u64> = (0..12).collect();
        let order: Vec<usize> = (0..12).rev().collect();
        for workers in [1, 4] {
            let mut told = Vec::new();
            let begun = std::sync::Mutex::new(Vec::new());
            let made = each(
                (&items, &order),
                workers,
                &|item, progress| {
                    begun.lock().unwrap().push(*item);
                    progress(item * 10);
                    std::thread::sleep(Duration::from_millis(1 + item % 3));
                    Ok(item * 2)
                },
                &mut |index, said| told.push((index, said)),
            )
            .unwrap();
            assert_eq!(made, (0..12).map(|item| item * 2).collect::<Vec<_>>());
            told.sort_unstable();
            let wanted: Vec<(usize, u64)> = (0..12).map(|at| (at, at as u64 * 10)).collect();
            assert_eq!(told, wanted);
            assert_eq!(begun.into_inner().unwrap()[0], 11);
        }
    }

    /// The failure is told, and not that the others gave up for it; none is begun after it, and those that had begun end.
    #[test]
    fn the_others_give_up_after_a_failure() {
        let items: Vec<usize> = (0..50).collect();
        let order: Vec<usize> = (0..50).collect();
        let (begun, gave_up) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let failed = each::<_, (), ()>(
            (&items, &order),
            4,
            &|item, _| {
                let _ = begun.fetch_add(1, Ordering::Relaxed);
                if *item == 2 {
                    std::thread::sleep(Duration::from_millis(20));
                    return Err(invalid("the third one"));
                }
                // (As a long transcode, which looks for a stop once a picture.)
                for _ in 0..2000 {
                    if disccraft_transcode::stop_requested() {
                        let _ = gave_up.fetch_add(1, Ordering::Relaxed);
                        return Err(invalid("stopped"));
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Ok(())
            },
            &mut |_, ()| {},
        );
        assert!(failed.unwrap_err().to_string().contains("the third one"));
        assert_eq!(begun.load(Ordering::Relaxed), 4);
        assert_eq!(gave_up.load(Ordering::Relaxed), 3);
        assert!(!disccraft_transcode::stop_requested());
    }
}
