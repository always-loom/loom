//! Bounded concurrency for parallel work such as subagent batches.

use futures_util::future::join_all;
use std::error::Error as StdError;
use std::fmt;
use std::future::Future;
use std::sync::Arc;
use tokio::sync::Semaphore;

const DEFAULT_MAX_CONCURRENCY: usize = 4;
const MAX_CONCURRENCY: usize = 64;

/// Configuration for a bounded parallel batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParallelConfig {
    pub max_concurrency: usize,
}

impl Default for ParallelConfig {
    fn default() -> Self {
        Self {
            max_concurrency: DEFAULT_MAX_CONCURRENCY,
        }
    }
}

impl ParallelConfig {
    pub fn new(max_concurrency: usize) -> Self {
        Self { max_concurrency }
    }

    pub fn validate(&self) -> Result<(), ParallelError> {
        if self.max_concurrency == 0 {
            return Err(ParallelError::ZeroConcurrency);
        }
        if self.max_concurrency > MAX_CONCURRENCY {
            return Err(ParallelError::TooManyConcurrency(self.max_concurrency));
        }
        Ok(())
    }
}

/// Errors returned by the parallel helpers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParallelError {
    ZeroConcurrency,
    TooManyConcurrency(usize),
}

impl fmt::Display for ParallelError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroConcurrency => write!(formatter, "max concurrency must be greater than zero"),
            Self::TooManyConcurrency(limit) => write!(
                formatter,
                "max concurrency {limit} exceeds the supported limit of {MAX_CONCURRENCY}"
            ),
        }
    }
}

impl StdError for ParallelError {}

/// Run tasks with at most `max_concurrency` active at once.
///
/// Results are returned in input order. Each task is a closure that produces a
/// future; the future is polled only after a permit is available, so the
/// executor itself does not spawn tasks.
pub async fn run_parallel<T, E, F, Fut>(
    config: &ParallelConfig,
    tasks: Vec<F>,
) -> Result<Vec<Result<T, E>>, ParallelError>
where
    F: FnOnce() -> Fut + Send,
    Fut: Future<Output = Result<T, E>> + Send,
    T: Send,
    E: Send,
{
    config.validate()?;
    let semaphore = Arc::new(Semaphore::new(config.max_concurrency));
    let futures = tasks
        .into_iter()
        .map(|task| {
            let semaphore = Arc::clone(&semaphore);
            async move {
                // The semaphore is never closed, so this cannot fail.
                let _permit = semaphore
                    .acquire_owned()
                    .await
                    .expect("semaphore is never closed");
                task().await
            }
        })
        .collect::<Vec<_>>();
    Ok(join_all(futures).await)
}

/// Like [`run_parallel`], but each task returns its value directly instead of a
/// `Result`. Useful when a batch runner captures failures into result values.
pub async fn run_parallel_values<T, F, Fut>(
    config: &ParallelConfig,
    tasks: Vec<F>,
) -> Result<Vec<T>, ParallelError>
where
    F: FnOnce() -> Fut + Send,
    Fut: Future<Output = T> + Send,
    T: Send,
{
    config.validate()?;
    let semaphore = Arc::new(Semaphore::new(config.max_concurrency));
    let futures = tasks
        .into_iter()
        .map(|task| {
            let semaphore = Arc::clone(&semaphore);
            async move {
                let _permit = semaphore
                    .acquire_owned()
                    .await
                    .expect("semaphore is never closed");
                task().await
            }
        })
        .collect::<Vec<_>>();
    Ok(join_all(futures).await)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use tokio::time::{sleep, Duration};

    fn counted_config(max: usize) -> ParallelConfig {
        ParallelConfig::new(max)
    }

    #[tokio::test]
    async fn limits_concurrency_and_preserves_input_order() {
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let mut tasks = Vec::new();
        for index in 0..6 {
            let active = Arc::clone(&active);
            let peak = Arc::clone(&peak);
            tasks.push(move || {
                let active = Arc::clone(&active);
                let peak = Arc::clone(&peak);
                async move {
                    let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    sleep(Duration::from_millis(20)).await;
                    active.fetch_sub(1, Ordering::SeqCst);
                    Ok::<usize, usize>(index + 1)
                }
            });
        }

        let results = run_parallel(&counted_config(2), tasks)
            .await
            .unwrap()
            .into_iter()
            .map(Result::unwrap)
            .collect::<Vec<_>>();
        assert_eq!(results, vec![1, 2, 3, 4, 5, 6]);
        assert!(peak.load(Ordering::SeqCst) <= 2);
    }

    #[tokio::test]
    async fn preserves_order_when_one_task_fails() {
        fn task(
            result: Result<i32, &'static str>,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<i32, &'static str>> + Send>>
        {
            Box::pin(async move { result })
        }
        let tasks: Vec<_> = vec![|| task(Ok(1)), || task(Err("failed")), || task(Ok(3))];
        let results = run_parallel(&counted_config(2), tasks).await.unwrap();
        assert_eq!(results[0].unwrap(), 1);
        assert_eq!(results[1].unwrap_err(), "failed");
        assert_eq!(results[2].unwrap(), 3);
    }

    #[tokio::test]
    async fn values_helper_also_preserves_order() {
        let tasks: Vec<_> = (0..4)
            .map(|value| {
                move || {
                    let value = value;
                    async move { value * 2 }
                }
            })
            .collect();
        let results = run_parallel_values(&counted_config(3), tasks)
            .await
            .unwrap();
        assert_eq!(results, vec![0, 2, 4, 6]);
    }

    #[tokio::test]
    async fn rejects_zero_and_excessive_concurrency() {
        assert_eq!(
            run_parallel::<i32, &'static str, _, _>(
                &counted_config(0),
                Vec::<fn() -> std::future::Ready<Result<i32, &'static str>>>::new(),
            )
            .await
            .unwrap_err(),
            ParallelError::ZeroConcurrency
        );
        assert_eq!(
            run_parallel::<i32, &'static str, _, _>(
                &counted_config(65),
                Vec::<fn() -> std::future::Ready<Result<i32, &'static str>>>::new()
            )
            .await
            .unwrap_err(),
            ParallelError::TooManyConcurrency(65)
        );
    }
}
