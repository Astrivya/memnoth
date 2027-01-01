/// Report produced at the end of an ingest run.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct IngestReport {
    /// Number of files seen during the walk.
    pub files_seen: u64,
    /// Number of files actually ingested (new or changed).
    pub files_ingested: u64,
    /// Number of files skipped as unchanged.
    pub files_unchanged: u64,
    /// Number of files skipped because they could not be read as text.
    pub files_skipped: u64,
    /// Number of files whose vault write failed (a real error, not unchanged).
    #[serde(default)]
    pub files_failed: u64,
    /// Number of entities created.
    pub entities_created: u64,
    /// Number of relations created.
    pub relations_created: u64,
    /// Number of observations created.
    pub observations_created: u64,
    /// Number of calls created.
    pub calls_created: u64,
    /// Number of calls unresolved.
    pub calls_unresolved: u64,
}
/// Progress callback: invoked with files seen count and relative path.
pub type ProgressFn = Box<dyn FnMut(u64, &str)>;
/// Supported source file extensions for ingestion.
const SOURCE_EXTENSIONS: &[&str] = &[
    "rs", "py", "js", "ts", "jsx", "tsx", "go", "java", "cpp", "cc", "cxx", "c", "h", "hpp", "md",
    "txt", "toml", "yaml", "yml", "json",
];
