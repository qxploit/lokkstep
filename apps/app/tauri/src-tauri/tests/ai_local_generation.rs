//! Real on-device generation with a downloaded GGUF model.
//!
//! Ignored by default (needs a model file and takes seconds). Run with:
//!
//! ```sh
//! LOKKSTEP_TEST_GGUF=/path/to/qwen2.5-0.5b-instruct-q4_k_m.gguf \
//!   cargo test -p lokkstep-desktop --release --test ai_local_generation -- --ignored --nocapture
//! ```
#![cfg(feature = "ai-cpu")]

use lokkstep_desktop_lib::ai_local::backend::{compiled_backends, recommend};
use lokkstep_desktop_lib::ai_local::engine::{
    ChatJob, ChatMessage, ChatOptions, EngineEvent, EngineHandle, FinishReason, LoadJob,
};
use lokkstep_desktop_lib::ai_local::hardware::detect;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, mpsc};
use std::time::Duration;

#[test]
#[ignore = "needs a GGUF model: set LOKKSTEP_TEST_GGUF"]
fn generates_tokens_locally() {
    let path = std::env::var("LOKKSTEP_TEST_GGUF").expect("set LOKKSTEP_TEST_GGUF");
    let size_bytes = std::fs::metadata(&path).expect("model file").len();
    let profile = detect();
    let recommendation = recommend(&profile, &compiled_backends());
    println!("hardware: {profile:#?}\nrecommendation: {recommendation:#?}");

    let (events_tx, events) = mpsc::channel();
    let engine = EngineHandle::spawn(Arc::new(move |event| {
        let _ = events_tx.send(event);
    }))
    .expect("engine starts");

    let info = engine
        .load_blocking(LoadJob {
            model_id: "test".into(),
            path: path.into(),
            size_bytes,
            backend: recommendation.backend,
            explicit: false,
            recommendation,
            context_size: None,
        })
        .expect("model loads");
    println!("loaded: {info:#?}");

    let run = |request_id: &str, max_tokens: u32, cancel: Arc<AtomicBool>| {
        engine
            .chat(ChatJob {
                request_id: request_id.into(),
                messages: vec![
                    ChatMessage {
                        role: "system".into(),
                        content: "You are a concise assistant.".into(),
                    },
                    ChatMessage {
                        role: "user".into(),
                        content: "In two sentences, why is the sky blue?".into(),
                    },
                ],
                options: ChatOptions {
                    max_tokens: Some(max_tokens),
                    temperature: Some(0.0),
                    ..ChatOptions::default()
                },
                cancel,
            })
            .expect("queued");
    };

    run("r1", 96, Arc::default());
    let mut text = String::new();
    let done = loop {
        match events
            .recv_timeout(Duration::from_secs(120))
            .expect("event")
        {
            EngineEvent::Token(token) => text.push_str(&token.text),
            EngineEvent::Done(done) => break done,
            EngineEvent::Error(error) => panic!("generation failed: {error:?}"),
        }
    };
    println!("answer: {text}\ndone: {done:#?}");
    assert!(done.completion_tokens > 0);
    assert!(!text.trim().is_empty());
    println!(
        "SPEED: {:.1} tokens/s generation, prompt {} tokens in {} ms, backend {:?}",
        done.tokens_per_second, done.prompt_tokens, done.prompt_ms, info.backend
    );

    // A request cancelled before it starts finishes at once as cancelled.
    run("r2", 96, Arc::new(AtomicBool::new(true)));
    match events.recv_timeout(Duration::from_secs(30)).expect("event") {
        EngineEvent::Done(done) => assert_eq!(done.finish_reason, FinishReason::Cancelled),
        other => panic!("expected cancelled done, got {other:?}"),
    }

    engine.unload_blocking().expect("unloads");
}
