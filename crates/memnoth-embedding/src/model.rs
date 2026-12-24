/// A dense embedding vector.
///
/// Vectors are normalized to unit length so cosine similarity is a dot product.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmbeddingVec {
    pub(crate) data: Vec<f32>,
    pub(crate) dim: usize,
}
impl EmbeddingVec {
    /// Create a new zeroed embedding vector.
    pub fn new(dim: usize) -> Self {
        EmbeddingVec {
            data: vec![0.0; dim],
            dim,
        }
    }

    /// Create an embedding vector from raw data.
    pub fn from_vec(data: Vec<f32>) -> Self {
        let dim = data.len();
        EmbeddingVec { data, dim }
    }

    /// Get the dimension of this vector.
    pub fn dim(&self) -> usize {
        self.dim
    }

    /// Get a reference to the underlying data.
    pub fn as_slice(&self) -> &[f32] {
        &self.data
    }

    /// Compute cosine similarity with another vector (requires same dimension).
    pub fn cosine_similarity(&self, other: &EmbeddingVec) -> Result<f32> {
        if self.dim != other.dim {
            anyhow::bail!("dimension mismatch: {} vs {}", self.dim, other.dim);
        }
        let dot: f32 = self
            .data
            .iter()
            .zip(other.data.iter())
            .map(|(a, b)| a * b)
            .sum();
        let norm_a: f32 = self.data.iter().map(|a| a * a).sum::<f32>().sqrt();
        let norm_b: f32 = other.data.iter().map(|b| b * b).sum::<f32>().sqrt();
        if norm_a == 0.0 || norm_b == 0.0 {
            Ok(0.0)
        } else {
            Ok(dot / (norm_a * norm_b))
        }
    }

    /// Normalize this vector to unit length.
    pub fn normalize(&mut self) {
        let norm: f32 = self.data.iter().map(|a| a * a).sum::<f32>().sqrt();
        if norm > 0.0 {
            for v in self.data.iter_mut() {
                *v /= norm;
            }
        }
    }
}
impl Deref for EmbeddingVec {
    type Target = [f32];

    fn deref(&self) -> &Self::Target {
        &self.data
    }
}
impl DerefMut for EmbeddingVec {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.data
    }
}
impl From<Vec<f32>> for EmbeddingVec {
    fn from(data: Vec<f32>) -> Self {
        Self::from_vec(data)
    }
}
/// The embedding model.
pub struct Embedder {
    pub(crate) dim: usize,
    pub(crate) model_id: String,
}
impl Embedder {
    /// Create a new embedder.
    pub fn new(dim: usize, model_id: impl Into<String>) -> Self {
        Embedder {
            dim,
            model_id: model_id.into(),
        }
    }

    /// Load the embedder from a model directory.
    ///
    /// This build has no ONNX runtime: the loader checks that the directory
    /// exists and returns the deterministic stub embedder, so callers that
    /// probe for a model behave the same way they do against the real one.
    pub fn load_from_dir(path: &std::path::Path) -> Result<Self> {
        if !path.is_dir() {
            anyhow::bail!("embedding model directory not found: {}", path.display());
        }
        Ok(Self::new(384, "all-MiniLM-L6-v2"))
    }

    /// Get the embedding dimension.
    pub fn dim(&self) -> usize {
        self.dim
    }

    /// Embed a passage into a vector.
    pub fn embed(&self, text: &str) -> Result<EmbeddingVec> {
        Ok(EmbeddingVec {
            data: deterministic_hash_embed(text, self.dim),
            dim: self.dim,
        })
    }

    /// Get the model ID.
    pub fn model_id(&self) -> &str {
        &self.model_id
    }
}
/// Cross-encoder reranker (optional, behind `semantic` feature).
///
/// On non-ONNX builds this is a stub; `rerank` returns `None` and callers
/// fall back to lexical order.
pub struct CrossEncoder {
    _private: (),
}
impl CrossEncoder {
    /// Create a new cross-encoder.
    pub fn new() -> Result<Self> {
        Ok(CrossEncoder { _private: () })
    }

    /// Load the cross-encoder from a model directory.
    ///
    /// As with [`Embedder::load_from_dir`], there is no ONNX runtime in this
    /// build: an existing directory yields the stub encoder, which reranks
    /// nothing and lets the caller keep its lexical order.
    pub fn load_from_dir(path: &std::path::Path) -> Result<Self> {
        if !path.is_dir() {
            anyhow::bail!(
                "cross-encoder model directory not found: {}",
                path.display()
            );
        }
        Self::new()
    }

    /// Rerank candidates given a query.
    ///
    /// Returns `None` when no cross-encoder model is installed.
    pub fn rerank(&self, _query: &str, _candidates: &[String]) -> Result<Option<Vec<f32>>> {
        Ok(None)
    }
}
