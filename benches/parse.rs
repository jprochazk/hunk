use hunk::Patch;
use std::{hint::black_box, time::Instant};

fn main() {
    let mut input = String::new();
    for file in 0..50 {
        input.push_str(&format!("diff --git a/src/{file}.rs b/src/{file}.rs\n--- a/src/{file}.rs\n+++ b/src/{file}.rs\n@@ -1,50 +1,50 @@\n"));
        input.push_str(&"-    let result = old_value.compute(input);\n".repeat(50));
        input.push_str(&"+    let result = new_value.compute(input);\n".repeat(50));
    }
    for size in [input.len(), 8192] {
        let mut samples = Vec::new();
        for _ in 0..501 {
            let start = Instant::now();
            let mut patch = Patch::default();
            for chunk in input.as_bytes().chunks(size) {
                patch.feed(black_box(chunk));
            }
            patch.finish();
            black_box(&patch);
            samples.push(start.elapsed());
            assert_eq!(patch.files[49].hunks[0].rows.len(), 100);
        }
        samples.sort_unstable();
        println!(
            "5,000 rows, 50 files, {size} byte chunks: median {:?}, p95 {:?}",
            samples[250], samples[475]
        );
    }
}
