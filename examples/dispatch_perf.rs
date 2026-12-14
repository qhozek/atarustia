//! Offline benchmark: cargo run --release --locked --example dispatch_perf
use atarustia::dispatcher::{RateLimit, Seen};
use std::time::Instant;

fn main() {
    for peers in [1, 128, 4096] {
        let mut rate = RateLimit::default();
        let mut seen = Seen::default();
        for i in 0..peers {
            assert!(rate.accept(i, i));
        }
        let start = Instant::now();
        for id in 0..10_000 {
            let chat = i64::from(id) % peers;
            assert!(seen.insert(chat, id));
            assert!(!seen.insert(chat, id));
            std::hint::black_box(rate.accept(chat, chat));
        }
        println!("{peers} peers: {:?}", start.elapsed());
    }
}
