//! ⚠️ `coverage.rs` and the corpus half of `tests/corpus` need `--features
//! corpus`. Without it they compile out, and `cargo test` passes without having
//! checked them. Setting `DRAWBAR_CORPUS_ROOT` says the caller meant to run them.

#[test]
fn corpus_env_without_the_corpus_feature_is_a_mistake() {
    #[cfg(not(feature = "corpus"))]
    assert!(
        std::env::var_os("DRAWBAR_CORPUS_ROOT").is_none(),
        "DRAWBAR_CORPUS_ROOT is set but --features corpus is off, so the corpus suites \
         did not run. To run them:\n    \
         cargo test --workspace --features drawbar-usb/replay,drawbar-format/corpus"
    );
}
