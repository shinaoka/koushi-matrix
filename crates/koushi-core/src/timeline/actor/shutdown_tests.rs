use std::time::Duration;

use tokio::sync::{mpsc, oneshot};

use super::{
    ThreadSummaryProjectionIngress, TimelineActorCleanupIngress, TimelineActorHandle,
    TimelineSendEnqueueContext,
};
use crate::executor;

#[tokio::test]
async fn explicit_stop_lets_the_actor_join_its_own_children() {
    let (cleanup, mut cleanup_rx) = TimelineActorCleanupIngress::channel();
    let (child_started, started) = oneshot::channel();
    let (children_joined, mut joined) = oneshot::channel();
    let (tx, _rx) = mpsc::channel(1);
    let actor_task = executor::spawn(async move {
        let mut child = executor::AbortOnDrop::new(executor::spawn(async move {
            let _ = child_started.send(());
            std::future::pending::<()>().await;
        }));
        cleanup_rx.changed().await.expect("stop signal");
        child.abort();
        child.settle().await;
        let _ = children_joined.send(());
    });
    started.await.expect("the actor starts its child");
    let handle = TimelineActorHandle {
        tx,
        control_tx: None,
        thread_summary_projection: ThreadSummaryProjectionIngress::channel().0,
        position_rx: None,
        task: Some(actor_task),
        auxiliary_tasks: Vec::new(),
        subscription_generation: None,
        enqueue_context: Some(TimelineSendEnqueueContext::CleanupProbe { cleanup }),
    };

    executor::timeout(Duration::from_secs(2), handle.stop())
        .await
        .expect("stop settles");
    assert_eq!(joined.try_recv(), Ok(()));
}
