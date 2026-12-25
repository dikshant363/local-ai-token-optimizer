use criterion::{Criterion, black_box, criterion_group, criterion_main};
use lato_cache::{
    CacheLookup, CacheTokenUsage, CacheWriteRequest, ExactCache, ExactCacheConfig, test_cache_key,
};
use lato_storage::{BlobStore, Database, DatabaseConfig};
use tempfile::TempDir;

fn setup_cache(dir: &TempDir) -> ExactCache {
    let db = Database::open(&DatabaseConfig::new(dir.path().join("lato.db"))).expect("db");
    let blobs =
        BlobStore::open(dir.path().join("blobs"), true, 3, 16 * 1024 * 1024).expect("blobs");
    ExactCache::new(db, blobs, ExactCacheConfig::default())
}

fn bench_exact_cache(c: &mut Criterion) {
    let dir = TempDir::new().expect("tempdir");
    let cache = setup_cache(&dir);

    let payload = serde_json::json!({
        "id": "bench-resp",
        "model": "gpt-4o",
        "content": "Rust ownership guarantees memory safety without a garbage collector. ".repeat(32)
    })
    .to_string()
    .into_bytes();

    // Seed 500 entries so SQLite index lookup reflects a realistic local cache.
    for i in 0..500u64 {
        let k = test_cache_key("default", "openai", "gpt-4o", &format!("prompt-{i}"));
        cache
            .put(CacheWriteRequest {
                key: k,
                payload: payload.clone(),
                usage: CacheTokenUsage {
                    input_tokens: Some(128),
                    output_tokens: Some(256),
                    provider_cached_tokens: None,
                },
                ttl_secs_override: None,
                tags: vec!["bench".into()],
            })
            .expect("seed put");
    }

    let hit_key = test_cache_key("default", "openai", "gpt-4o", "prompt-250");
    let miss_key = test_cache_key("default", "openai", "gpt-4o", "prompt-nonexistent");

    c.bench_function("exact_cache_hit_zstd_verified", |b| {
        b.iter(|| {
            let res = cache.get(black_box(&hit_key)).expect("get");
            assert!(matches!(res, CacheLookup::Hit(_)));
        });
    });

    c.bench_function("exact_cache_miss", |b| {
        b.iter(|| {
            let res = cache.get(black_box(&miss_key)).expect("get");
            assert!(matches!(res, CacheLookup::Miss));
        });
    });

    let mut write_idx = 10_000u64;
    c.bench_function("exact_cache_put_dedup_blob", |b| {
        b.iter(|| {
            write_idx += 1;
            let k = test_cache_key("default", "openai", "gpt-4o", &format!("write-{write_idx}"));
            cache
                .put(CacheWriteRequest {
                    key: k,
                    payload: black_box(payload.clone()),
                    usage: CacheTokenUsage {
                        input_tokens: Some(128),
                        output_tokens: Some(256),
                        provider_cached_tokens: None,
                    },
                    ttl_secs_override: None,
                    tags: vec![],
                })
                .expect("put");
        });
    });
}

criterion_group!(benches, bench_exact_cache);
criterion_main!(benches);
