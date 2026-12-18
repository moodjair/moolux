//! Feed every file of `fuzz/corpus/TARGET/` (and any other folder given) to its target, on stable
//! Rust and without libFuzzer: `cargo run --manifest-path fuzz/Cargo.toml --bin replay`.
//! A panic or an abort is a failure. Files the fuzzer finds and keeps in the corpus are replayed
//! the same way, so a crash it once found stays fixed.
use std::path::Path;

fn main() {
    let root = std::env::args().nth(1).unwrap_or_else(|| format!("{}/corpus", env!("CARGO_MANIFEST_DIR")));
    let targets: [(&str, fn(&[u8])); 4] = [("sftp", moolux_fuzz::sftp), ("ipp", moolux_fuzz::ipp), ("avdtp", moolux_fuzz::avdtp), ("sae", moolux_fuzz::sae)];
    let mut total = 0;
    for (name, run) in targets {
        let dir = Path::new(&root).join(name);
        let mut count = 0;
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            if let Ok(data) = std::fs::read(entry.path()) {
                run(&data);
                // Every prefix too: a parser must not trust a length it cannot see the end of.
                for cut in 0..data.len().min(256) {
                    run(&data[..cut]);
                }
                count += 1;
            }
        }
        println!("{:6} {} inputs", name, count);
        total += count;
    }
    assert!(total > 0, "no corpus found in {}", root);
}
