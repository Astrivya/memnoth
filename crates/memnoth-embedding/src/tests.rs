use super::*;

#[test]
fn cosine_similarity_identical() {
    let a = EmbeddingVec::from_vec(vec![1.0, 0.0, 0.0]);
    let b = EmbeddingVec::from_vec(vec![1.0, 0.0, 0.0]);
    assert!((a.cosine_similarity(&b).unwrap() - 1.0).abs() < 1e-6);
}

#[test]
fn cosine_similarity_orthogonal() {
    let a = EmbeddingVec::from_vec(vec![1.0, 0.0]);
    let b = EmbeddingVec::from_vec(vec![0.0, 1.0]);
    assert!((a.cosine_similarity(&b).unwrap() - 0.0).abs() < 1e-6);
}

#[test]
fn embedder_returns_correct_dim() {
    let e = Embedder::new(384, "test-model");
    assert_eq!(e.dim(), 384);
}
