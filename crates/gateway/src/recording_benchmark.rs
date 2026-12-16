use super::{CallGuard, ResponseMetadata};
use crate::execution::ExecutionBudget;
use serde_json::json;
use std::{path::Path, time::Instant};

const CHUNKS: usize = 912;
const CHUNK_BYTES: usize = 1024;

fn piece(index: usize, mixed: bool) -> String {
    let prefix = if mixed && index % 32 == 1 {
        "proj-synthetic-opaque-credential "
    } else {
        "中文段落 "
    };
    let suffix = if mixed && index.is_multiple_of(32) {
        " sk-"
    } else {
        " "
    };
    format!(
        "{prefix}{}{suffix}",
        "n".repeat(CHUNK_BYTES - prefix.len() - suffix.len())
    )
}

#[tokio::test]
#[ignore = "explicit native Release recording benchmark"]
async fn recording_stream_cost() {
    let mode = std::env::var("LOCALMUX_RECORDING_BENCH_MODE").expect("select off, plain or mixed");
    assert!(matches!(mode.as_str(), "off" | "plain" | "mixed"));
    let enabled = mode != "off";
    let directory =
        std::env::temp_dir().join(format!("lmx-recording-bench-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&directory).unwrap();
    run_benchmark(&directory, &mode, enabled).await;
    std::fs::remove_dir_all(directory).unwrap();
}

async fn run_benchmark(directory: &Path, mode: &str, enabled: bool) {
    let database = directory.join("calls.sqlite");
    let pool = localmux_storage::open(&database).await.unwrap();
    localmux_storage::set_recording(&pool, enabled)
        .await
        .unwrap();
    let mut budget = ExecutionBudget::default();
    budget.snapshot_recording(&pool).await;
    let mut guard = CallGuard::start(&pool, None, "api", "chat", "fixture/model", true, true)
        .await
        .unwrap()
        .with_budget(budget);
    let call = guard.call();
    call.request(&json!([{"role":"user","content":"synthetic benchmark"}]))
        .await
        .unwrap();
    let mut elapsed = Vec::with_capacity(CHUNKS);
    let pieces: Vec<_> = (0..CHUNKS)
        .map(|index| piece(index, mode == "mixed"))
        .collect();
    let started = Instant::now();
    for chunk in &pieces {
        let start = Instant::now();
        call.answer(chunk).await.unwrap();
        elapsed.push(start.elapsed().as_nanos());
    }
    let capture_ns = started.elapsed().as_nanos();
    let first_ns = elapsed[0];
    let last_ns = elapsed[CHUNKS - 1];
    let (writes, payload_bytes) = call
        .capture
        .lock()
        .await
        .as_ref()
        .map(|capture| (capture.measured_writes, capture.measured_payload_bytes))
        .unwrap_or_default();
    call.result(&ResponseMetadata::default());
    let started = Instant::now();
    guard.persist().await.unwrap();
    let finalize_ns = started.elapsed().as_nanos();
    let id = guard.snapshot().unwrap().id;
    let content = localmux_storage::call_content(&pool, &id).await.unwrap();
    let wal_bytes = std::fs::metadata(directory.join("calls.sqlite-wal"))
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    if enabled {
        let output = content.unwrap();
        assert_eq!(output.state, "complete");
        let raw = pieces.concat();
        assert_eq!(output.answer, localmux_telemetry::redact_credentials(&raw));
    } else {
        assert!(content.is_none());
    }
    elapsed.sort_unstable();
    println!(
        "mode={mode} chunks={CHUNKS} raw_bytes={} writes={writes} payload_bytes={payload_bytes} first_ns={first_ns} last_ns={last_ns} p50_ns={} p95_ns={} capture_ns={capture_ns} finalize_ns={finalize_ns} wal_end_bytes={wal_bytes}",
        CHUNKS * CHUNK_BYTES,
        elapsed[(CHUNKS - 1) / 2],
        elapsed[(CHUNKS * 95).div_ceil(100) - 1],
    );
    pool.close().await;
}
