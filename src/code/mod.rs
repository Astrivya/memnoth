//! Grouped CLI modules: code.

pub mod cross_editor_twin;
pub mod exit_ramp_import;
#[cfg(feature = "graph-compression")]
pub mod graph_compression;
pub mod harness_compat_matrix;
pub mod harness_compat_matrix_verb;
pub mod incremental_index;
pub mod incremental_index_wire;
pub mod lsp_diag;
pub mod monorepo_sharding;
pub mod project_graph_sync;
pub mod symbol_conformance;
pub mod symbol_conformance_verb;
pub mod symbol_query_ir;
pub mod worktree;
