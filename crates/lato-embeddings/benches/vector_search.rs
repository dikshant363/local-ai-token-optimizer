use criterion::{BenchmarkId, Criterion, black_box, criterion_group, criterion_main};
use lato_embeddings::{l2_normalize, search_top_k};

fn make_vectors(count: usize, dims: usize) -> Vec<(String, Vec<f32>)> {
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let mut raw = Vec::with_capacity(dims);
        for d in 0..dims {
            let x = ((i.wrapping_mul(31) + d.wrapping_mul(17)) % 97) as f32 - 48.0;
            raw.push(x);
        }
        out.push((format!("k-{i}"), l2_normalize(&raw).expect("normalize")));
    }
    out
}

fn bench_vector_search(c: &mut Criterion) {
    let dims = 384;
    let query: Vec<f32> = (0..dims).map(|d| (d as f32 * 0.1).sin()).collect();

    let mut group = c.benchmark_group("exact_cosine_top1_384d");
    for count in [1_000usize, 10_000usize] {
        let dataset = make_vectors(count, dims);
        group.bench_with_input(BenchmarkId::from_parameter(count), &dataset, |b, ds| {
            b.iter(|| {
                let hits = search_top_k(black_box(&query), black_box(ds), 1, 0.9).expect("search");
                black_box(hits);
            });
        });
    }
    group.finish();
}

criterion_group!(benches, bench_vector_search);
criterion_main!(benches);
