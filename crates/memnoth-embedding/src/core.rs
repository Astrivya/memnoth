/// Generate a deterministic pseudo-random embedding from text.
fn deterministic_hash_embed(text: &str, dim: usize) -> Vec<f32> {
    let mut v = vec![0.0f32; dim];
    let bytes = text.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        let idx = (*b as usize + i) % dim;
        v[idx] += (*b as f32) / 255.0;
    }
    // Normalize
    let norm: f32 = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        for x in v.iter_mut() {
            *x /= norm;
        }
    }
    v
}
