//! The count of wire calls behind the `host_op` log and a deployment's transport line.

use app::services::server::host_trace::{self, HostRef, Op, Outcome, Reason, Trace, Transport};
use laravel::testing::prelude::*;

const HOST: HostRef = HostRef { server_id: 2 };

#[laravel::test]
async fn a_summary_counts_the_calls_made_since_it_started(_app: Application) -> laravel::Result<()> {
    let task = Op::Task("RolloutContainer");
    Trace::wire(Transport::AgentRpc, task, HOST).await.finish(Outcome::Ok);

    let mut deploy = Trace::measured(Op::Deploy, Some(HOST)).await;
    assert!(deploy.summary().starts_with("Transport: no server calls · "));

    Trace::wire(Transport::AgentTask, task, HOST).await.finish(Outcome::Ok);
    deploy.set_reason(Reason::NoLinkHere);
    let summary = deploy.summary();
    assert!(summary.starts_with("Transport: 1 host task · "), "{summary}");
    assert!(!summary.contains("no agent link"), "nothing fell back: {summary}");

    for _ in 0..2 {
        Trace::wire(Transport::Mailbox, task, HOST).await.finish(Outcome::Ok);
    }
    let summary = deploy.summary();
    let expected = "Transport: 1 host task, 2 mailbox calls · this process holds no agent link · ";
    assert!(summary.starts_with(expected), "{summary}");
    assert_eq!(host_trace::counts().await.total(), 4);
    Ok(())
}
