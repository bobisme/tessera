use std::num::NonZeroUsize;
use std::thread;

const MAX_WORKERS: usize = 32;
/// Address space for the stack of a worker, which can run a function as deeply
/// nested as the parser allows. Pages are used as they are needed.
const STACK: usize = 64 << 20;

/// Scoped CPU workers for independent, pure work. Each worker owns a contiguous
/// partition and can reuse its local state across the elements in it.
pub(crate) struct Workers(NonZeroUsize);

impl Workers {
    pub(crate) fn new(limit: NonZeroUsize) -> Self {
        Self(limit)
    }

    pub(crate) fn available() -> Self {
        Self::new(thread::available_parallelism().unwrap_or(NonZeroUsize::MIN))
    }

    pub(crate) fn serial() -> Self {
        Self::new(NonZeroUsize::MIN)
    }

    /// Run `work` for each partition, then return results in logical order.
    /// Worker callbacks may run ahead of a logically earlier checked failure,
    /// so the caller must establish purity before dispatch.
    pub(crate) fn map_chunks<T, R>(
        &self,
        input: &[T],
        work: impl Fn(usize, &[T]) -> R + Sync,
    ) -> Vec<R>
    where
        T: Sync,
        R: Send,
    {
        let count = self.0.get().min(MAX_WORKERS).min(input.len());
        if count <= 1 {
            return if input.is_empty() {
                Vec::new()
            } else {
                vec![work(0, input)]
            };
        }
        let width = input.len() / count;
        let remainder = input.len() % count;
        let result = thread::scope(|scope| {
            let work = &work;
            let mut jobs = Vec::with_capacity(count - 1);
            let mut start = 0;
            for worker in 0..count - 1 {
                let end = start + width + usize::from(worker < remainder);
                let chunk = &input[start..end];
                jobs.push(
                    thread::Builder::new()
                        .stack_size(STACK)
                        .spawn_scoped(scope, move || work(start, chunk))?,
                );
                start = end;
            }
            // The caller participates and counts toward the worker limit.
            let last = work(start, &input[start..]);
            let mut ordered = Vec::with_capacity(count);
            ordered.extend(jobs.into_iter().map(|job| job.join().unwrap()));
            ordered.push(last);
            Ok::<_, std::io::Error>(ordered)
        });
        // The scope has already joined admitted workers. Discard their
        // speculative results and retry the pure operation in one partition.
        result.unwrap_or_else(|_| vec![work(0, input)])
    }

    /// The exact sum. None if it, or an item, is no 64-bit integer.
    pub(crate) fn sum<T: Sync>(
        &self,
        input: &[T],
        integer: impl Fn(&T) -> Option<i64> + Sync,
    ) -> Option<i64> {
        // A sum of fewer than 2^64 words fits in 128 bits.
        let sums = self.map_chunks(input, |_, chunk| {
            let mut words = chunk.iter().map(&integer);
            words.try_fold(0, |sum, word| Some(sum + i128::from(word?)))
        });
        i64::try_from(sums.into_iter().sum::<Option<i128>>()?).ok()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Barrier, Mutex};

    use super::*;

    fn workers(count: usize) -> Workers {
        Workers::new(NonZeroUsize::new(count).unwrap())
    }

    #[test]
    fn map_uses_distinct_workers_and_keeps_input_order() {
        let main = thread::current().id();
        let barrier = Barrier::new(2);
        let completion = Mutex::new(Vec::new());
        let input = [10, 20, 30, 40, 50];
        let chunks = workers(2).map_chunks(&input, |start, items| {
            if start == 0 && items.len() < input.len() {
                barrier.wait();
            }
            let result = items.iter().map(|item| item * 2).collect::<Vec<_>>();
            completion
                .lock()
                .unwrap()
                .push((start, thread::current().id()));
            if start != 0 {
                barrier.wait();
            }
            result
        });
        let expected = workers(1).map_chunks(&input, |_, items| {
            items.iter().map(|item| item * 2).collect::<Vec<_>>()
        });
        let completion = completion.into_inner().unwrap();
        assert_eq!(completion[0], (3, main));
        assert_eq!(completion[1].0, 0);
        assert_ne!(completion[1].1, main);
        assert_eq!(
            chunks.into_iter().flatten().collect::<Vec<_>>(),
            expected.into_iter().flatten().collect::<Vec<_>>()
        );
        assert!(workers(8).map_chunks(&[] as &[i64], |_, _| ()).is_empty());
    }

    #[test]
    fn map_reports_earliest_logical_failure_even_if_it_finishes_last() {
        let barrier = Barrier::new(2);
        let completion = Mutex::new(Vec::new());
        let input = [Ok(0), Err("first"), Err("later"), Ok(3)];
        let chunks = workers(2).map_chunks(&input, |start, items| {
            if start == 0 && items.len() < input.len() {
                barrier.wait();
            }
            let result = items.iter().copied().collect::<Result<Vec<_>, _>>();
            completion.lock().unwrap().push(result.clone());
            if start != 0 {
                barrier.wait();
            }
            result
        });
        assert_eq!(
            completion.into_inner().unwrap(),
            [Err("later"), Err("first")]
        );
        assert_eq!(
            chunks.into_iter().collect::<Result<Vec<_>, _>>(),
            Err("first")
        );
    }

    #[test]
    fn parallel_sum_fails_only_if_the_result_does_not_fit() {
        const MAX: i64 = i64::MAX;
        const MIN: i64 = i64::MIN;
        for (input, expected) in [
            (&[][..], Some(0)),
            (&[MAX][..], Some(MAX)),
            (&[1, 2, 3, 4, 5][..], Some(15)),
            (&[MAX, 1, -1][..], Some(MAX)),
            (&[MIN, -1, 1][..], Some(MIN)),
            (&[MAX, 0, 0, 1][..], None),
            (&[MIN, 0, 0, -1, 0][..], None),
            (&[MIN, 0, MAX, 1][..], Some(0)),
            (&[MAX, MAX, MAX, MIN, MIN, MIN][..], Some(-3)),
        ] {
            for count in [1, 2, 3, 8] {
                let sum = workers(count).sum(input, |value| Some(*value));
                assert_eq!(sum, expected, "{input:?}");
            }
        }
        assert_eq!(workers(2).sum(&[1, 2], |_| None), None);
    }

    #[test]
    fn requested_workers_are_hard_capped() {
        let input = [0; MAX_WORKERS * 2];
        let partitions = workers(usize::MAX).map_chunks(&input, |_, chunk| chunk.len());
        assert!(partitions.len() <= MAX_WORKERS);
        assert_eq!(partitions.into_iter().sum::<usize>(), input.len());
    }
}
