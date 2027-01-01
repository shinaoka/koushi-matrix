//! Runs test bodies which own wiremock servers without a tokio coop budget
//! (#2879).
//!
//! Dropping a `wiremock::MockServer` or `wiremock::MockGuard` locks a tokio
//! `RwLock` inside `futures::executor::block_on`. When the surrounding tokio
//! task has used up its coop budget, that lock reports `Pending` and wakes
//! itself at once, and because the task cannot yield from inside a destructor
//! the budget is never refilled: the destructor spins forever.

use std::future::Future;

/// Runs `body` with an unlimited coop budget.
///
/// The mock servers and guards must be owned by `body`, so that they are
/// dropped inside it, whether it returns or panics.
pub(crate) async fn with_mock_servers<F: Future>(body: F) -> F::Output {
    tokio::task::unconstrained(body).await
}

#[cfg(test)]
mod tests {
    use std::{sync::mpsc, thread, time::Duration};

    use tokio::sync::RwLock;
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::any};

    use super::with_mock_servers;

    /// Uses more than tokio's coop budget of 128 without yielding.
    async fn exhaust_coop_budget() {
        let lock = RwLock::new(());
        std::future::poll_fn(|cx| {
            for _ in 0..1_000 {
                let _ = std::pin::pin!(lock.read()).poll(cx);
            }
            std::task::Poll::Ready(())
        })
        .await;
    }

    #[test]
    fn mock_servers_drop_after_the_coop_budget_is_exhausted() {
        let (done_sender, done) = mpsc::channel();

        // A spinning destructor cannot be cancelled, so it runs on a detached
        // thread and the test fails at the deadline.
        thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(with_mock_servers(async {
                    let server = MockServer::start().await;
                    let guard = Mock::given(any())
                        .respond_with(ResponseTemplate::new(200))
                        .mount_as_scoped(&server)
                        .await;
                    exhaust_coop_budget().await;
                    drop(guard);
                    drop(server);
                }));
            done_sender.send(()).unwrap();
        });

        done.recv_timeout(Duration::from_secs(20))
            .expect("dropping the mock guard and server should not spin");
    }
}
