//! Cross-instance event fan-out through Redis pub/sub. Runs only when
//! `REDIS_URL` is set (for example `redis://localhost:6379`).

use std::time::Duration;

use chrono::Utc;
use lokkstep_api::{
    cache,
    events::{DomainEvent, EventBroker},
};
use uuid::Uuid;

/// Broker as a separate API instance would build it.
fn instance(url: &str) -> EventBroker {
    let client = cache::client(url).unwrap();
    let manager = cache::connection_manager(&client).unwrap();
    EventBroker::with_redis(client, manager)
}

#[tokio::test]
async fn an_event_published_on_one_instance_reaches_another() {
    let Ok(url) = std::env::var("REDIS_URL") else {
        eprintln!("REDIS_URL not set: skipping Redis test");
        return;
    };
    let instance_a = instance(&url);
    let instance_b = instance(&url);
    let mut on_b = instance_b.subscribe();
    let mut on_a = instance_a.subscribe();
    // Give both listeners time to subscribe on Redis.
    tokio::time::sleep(Duration::from_millis(500)).await;

    let event = DomainEvent {
        id: Uuid::now_v7(),
        workspace_id: Some(Uuid::now_v7()),
        kind: "workspace.renamed".into(),
        payload: serde_json::json!({ "name": "From A" }),
        created_at: Utc::now(),
    };
    instance_a.publish(vec![event.clone()]).await;

    // Received from Redis, other events from parallel runs are skipped.
    for receiver in [&mut on_b, &mut on_a] {
        let received = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let candidate = receiver.recv().await.unwrap();
                if candidate.id == event.id {
                    return candidate;
                }
            }
        })
        .await
        .expect("event delivered through Redis within 5 s");
        assert_eq!(*received, event);
    }
}
