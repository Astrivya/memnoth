//! Ablation matrix benchmarks.
//!
//! Sweeps the harness across five binary ablation axes — memory, subagents, repo
//! map, compute and cache — producing a 32-cell matrix. Each cell is measured
//! against a scoreboard JSON, and its lifecycle state is tracked so the harness
//! knows which cells are measured, pending, failed, or explicitly out of scope.
//!
//! No scoreboard JSON is committed in this repository yet, so the default
//! matrix marks all 32 cells [`CellState::OutOfScope`] with
//! [`OUT_OF_SCOPE_REASON`] rather than pretending they are measured. A live
//! benchmark run (`mn bench run --ablation`) commits the full-pipeline cell and
//! leaves the rest explicitly out of scope until they are run.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Total cells in the ablation matrix: 5 binary axes = 32.
pub const TOTAL_CELLS: usize = 32;

/// Cells with committed scoreboard results in this repository.
///
/// No scoreboard JSON is committed yet, so this is zero. It must only be raised
/// when real measured results are committed alongside it.
pub const COMMITTED_CELLS: usize = 0;

/// Honest default reason for cells that have no measured result.
pub const OUT_OF_SCOPE_REASON: &str = "not measured: requires a live model/provider benchmark run (`mn bench run --ablation`); no committed result exists in this build";

/// One ablation axis: component enabled or disabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Axis {
    /// Component disabled for this cell.
    Off,
    /// Component enabled for this cell.
    On,
}

/// The five ablation axes of the matrix. The first three are the named contract
/// axes (memory, subagents, repo map); the remaining two are harness-internal
/// axes that complete the 32-cell grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum AblationAxis {
    /// Whether the memory vault is consulted.
    Memory,
    /// Whether subagent delegation is available.
    Subagents,
    /// Whether the code graph / repo map is consulted.
    RepoMap,
    /// Whether local compute (embedding / cross-encoder) is available.
    Compute,
    /// Whether result caching is enabled.
    Cache,
}

/// One cell of the ablation matrix: a setting for every axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AblationCell {
    pub memory: Axis,
    pub subagents: Axis,
    pub repo_map: Axis,
    pub compute: Axis,
    pub cache: Axis,
}

impl AblationCell {
    /// Whether every axis is enabled (the full-pipeline reference cell).
    pub fn is_full(self) -> bool {
        self.memory == Axis::On
            && self.subagents == Axis::On
            && self.repo_map == Axis::On
            && self.compute == Axis::On
            && self.cache == Axis::On
    }

    /// Whether every axis is disabled (the bare control cell).
    pub fn is_control(self) -> bool {
        self.memory == Axis::Off
            && self.subagents == Axis::Off
            && self.repo_map == Axis::Off
            && self.compute == Axis::Off
            && self.cache == Axis::Off
    }

    /// Compact human-readable label for reports (e.g. `m=On s=Off r=On c=Off k=On`).
    pub fn label(self) -> String {
        let axis = |a: Axis| match a {
            Axis::On => "On",
            Axis::Off => "Off",
        };
        format!(
            "m={} s={} r={} c={} k={}",
            axis(self.memory),
            axis(self.subagents),
            axis(self.repo_map),
            axis(self.compute),
            axis(self.cache),
        )
    }

    /// Parse the label produced by [`AblationCell::label`].
    fn from_label(label: &str) -> Result<Self, String> {
        let parse_axis = |value: &str| match value {
            "On" => Ok(Axis::On),
            "Off" => Ok(Axis::Off),
            other => Err(format!("invalid axis value {other:?}")),
        };
        let mut memory = None;
        let mut subagents = None;
        let mut repo_map = None;
        let mut compute = None;
        let mut cache = None;
        for part in label.split_whitespace() {
            let Some((name, value)) = part.split_once('=') else {
                return Err(format!("invalid cell label component {part:?}"));
            };
            let axis = parse_axis(value)?;
            match name {
                "m" => memory = Some(axis),
                "s" => subagents = Some(axis),
                "r" => repo_map = Some(axis),
                "c" => compute = Some(axis),
                "k" => cache = Some(axis),
                other => return Err(format!("unknown axis {other:?} in cell label")),
            }
        }
        Ok(Self {
            memory: memory.ok_or_else(|| "missing m axis".to_string())?,
            subagents: subagents.ok_or_else(|| "missing s axis".to_string())?,
            repo_map: repo_map.ok_or_else(|| "missing r axis".to_string())?,
            compute: compute.ok_or_else(|| "missing c axis".to_string())?,
            cache: cache.ok_or_else(|| "missing k axis".to_string())?,
        })
    }
}

/// Lifecycle state of one cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum CellState {
    /// Not yet measured.
    Pending,
    /// Measurement in progress.
    Running,
    /// Measurement complete; result committed to the scoreboard.
    Done,
    /// Measurement failed.
    Failed,
    /// Explicitly not measured, with a reason recorded in
    /// [`AblationMatrix::reasons`].
    OutOfScope,
}

/// Committed scoreboard value for one cell, deserialised from committed JSON.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScoreboardEntry {
    /// The cell this result belongs to.
    pub cell: AblationCell,
    /// The metric that was measured (e.g. "recall@10", "p99_latency_ms").
    pub metric: String,
    /// The measured value.
    pub value: f64,
    /// Path to the committed JSON file this entry was loaded from.
    pub source: String,
}

/// The scoreboard: all committed results indexed by cell.
#[derive(Debug, Clone, Default)]
pub struct Scoreboard {
    pub entries: BTreeMap<AblationCell, ScoreboardEntry>,
}

impl Serialize for Scoreboard {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut s = serializer.serialize_struct("Scoreboard", 1)?;
        let keyed: BTreeMap<String, &ScoreboardEntry> = self
            .entries
            .iter()
            .map(|(cell, entry)| (cell.label(), entry))
            .collect();
        s.serialize_field("entries", &keyed)?;
        s.end()
    }
}

impl<'de> Deserialize<'de> for Scoreboard {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Wire {
            #[serde(default)]
            entries: BTreeMap<String, ScoreboardEntry>,
        }
        let wire = Wire::deserialize(deserializer)?;
        let entries = wire
            .entries
            .into_iter()
            .map(|(key, entry)| {
                AblationCell::from_label(&key)
                    .map(|cell| (cell, entry))
                    .map_err(serde::de::Error::custom)
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { entries })
    }
}

impl Scoreboard {
    /// Load committed scoreboard entries from JSON text.
    ///
    /// The expected JSON shape is an array of objects, each with `cell`
    /// (serialised [`AblationCell`]), `metric`, `value` and `source` fields.
    pub fn from_json(json: &str) -> Result<Self> {
        let entries: Vec<ScoreboardEntry> = serde_json::from_str(json)?;
        Ok(Self {
            entries: entries.into_iter().map(|e| (e.cell, e)).collect(),
        })
    }

    /// The committed entry for a cell, if any.
    pub fn get(&self, cell: &AblationCell) -> Option<&ScoreboardEntry> {
        self.entries.get(cell)
    }

    /// Number of committed cells.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// The ablation matrix: cell lifecycle states plus the committed scoreboard.
#[derive(Debug, Clone)]
pub struct AblationMatrix {
    /// State of each cell.
    pub states: BTreeMap<AblationCell, CellState>,
    /// Why a cell is [`CellState::OutOfScope`].
    pub reasons: BTreeMap<AblationCell, String>,
    /// Committed scoreboard entries.
    pub scoreboard: Scoreboard,
}

impl Serialize for AblationMatrix {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut s = serializer.serialize_struct("AblationMatrix", 3)?;
        let states: BTreeMap<String, CellState> = self
            .states
            .iter()
            .map(|(cell, state)| (cell.label(), *state))
            .collect();
        let reasons: BTreeMap<String, &String> = self
            .reasons
            .iter()
            .map(|(cell, reason)| (cell.label(), reason))
            .collect();
        s.serialize_field("states", &states)?;
        s.serialize_field("reasons", &reasons)?;
        s.serialize_field("scoreboard", &self.scoreboard)?;
        s.end()
    }
}

impl<'de> Deserialize<'de> for AblationMatrix {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Wire {
            #[serde(default)]
            states: BTreeMap<String, CellState>,
            #[serde(default)]
            reasons: BTreeMap<String, String>,
            #[serde(default)]
            scoreboard: Scoreboard,
        }
        let wire = Wire::deserialize(deserializer)?;
        let states = wire
            .states
            .into_iter()
            .map(|(key, state)| {
                AblationCell::from_label(&key)
                    .map(|cell| (cell, state))
                    .map_err(serde::de::Error::custom)
            })
            .collect::<Result<_, _>>()?;
        let reasons = wire
            .reasons
            .into_iter()
            .map(|(key, reason)| {
                AblationCell::from_label(&key)
                    .map(|cell| (cell, reason))
                    .map_err(serde::de::Error::custom)
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            states,
            reasons,
            scoreboard: wire.scoreboard,
        })
    }
}

impl Default for AblationMatrix {
    /// A fresh matrix has every one of the 32 cells present and explicitly
    /// `OutOfScope` with [`OUT_OF_SCOPE_REASON`]: no cell is secretly omitted
    /// and none claims to be measured without a committed result.
    fn default() -> Self {
        let cells = Self::all_cells();
        let states = cells
            .iter()
            .copied()
            .map(|cell| (cell, CellState::OutOfScope))
            .collect();
        let reasons = cells
            .into_iter()
            .map(|cell| (cell, OUT_OF_SCOPE_REASON.to_string()))
            .collect();
        Self {
            states,
            reasons,
            scoreboard: Scoreboard::default(),
        }
    }
}

impl AblationMatrix {
    /// Every cell of the 32-cell matrix, in ablation order (control first,
    /// then single-axis flips, then the full pipeline last).
    pub fn all_cells() -> Vec<AblationCell> {
        let axes = [Axis::Off, Axis::On];
        let mut out = Vec::with_capacity(TOTAL_CELLS);
        for &m in &axes {
            for &s in &axes {
                for &r in &axes {
                    for &c in &axes {
                        for &k in &axes {
                            out.push(AblationCell {
                                memory: m,
                                subagents: s,
                                repo_map: r,
                                compute: c,
                                cache: k,
                            });
                        }
                    }
                }
            }
        }
        out
    }

    /// Cells whose state is [`CellState::Done`].
    pub fn done(&self) -> Vec<AblationCell> {
        self.states
            .iter()
            .filter_map(|(cell, state)| {
                if *state == CellState::Done {
                    Some(*cell)
                } else {
                    None
                }
            })
            .collect()
    }

    /// Cells still [`CellState::Pending`].
    pub fn pending(&self) -> Vec<AblationCell> {
        self.states
            .iter()
            .filter_map(|(cell, state)| {
                if *state == CellState::Pending {
                    Some(*cell)
                } else {
                    None
                }
            })
            .collect()
    }

    /// Cells whose state is [`CellState::Failed`].
    pub fn failed(&self) -> Vec<AblationCell> {
        self.states
            .iter()
            .filter_map(|(cell, state)| {
                if *state == CellState::Failed {
                    Some(*cell)
                } else {
                    None
                }
            })
            .collect()
    }

    /// Cells whose state is [`CellState::OutOfScope`].
    pub fn out_of_scope(&self) -> Vec<AblationCell> {
        self.states
            .iter()
            .filter_map(|(cell, state)| {
                if *state == CellState::OutOfScope {
                    Some(*cell)
                } else {
                    None
                }
            })
            .collect()
    }

    /// Recorded reason for an out-of-scope cell, if any.
    pub fn reason(&self, cell: &AblationCell) -> Option<&str> {
        if self.states.get(cell) == Some(&CellState::OutOfScope) {
            self.reasons.get(cell).map(String::as_str)
        } else {
            None
        }
    }

    /// Mark a cell explicitly out of scope with a reason. An empty reason falls
    /// back to [`OUT_OF_SCOPE_REASON`] so no out-of-scope cell is reasonless.
    pub fn mark_out_of_scope(&mut self, cell: AblationCell, reason: impl Into<String>) {
        let reason = reason.into();
        let reason = if reason.trim().is_empty() {
            OUT_OF_SCOPE_REASON.to_string()
        } else {
            reason
        };
        self.states.insert(cell, CellState::OutOfScope);
        self.reasons.insert(cell, reason);
    }

    /// Mark a cell's state. Any stale out-of-scope reason is cleared when the
    /// cell moves to another state.
    pub fn set_state(&mut self, cell: AblationCell, state: CellState) {
        self.states.insert(cell, state);
        if state == CellState::OutOfScope {
            self.reasons
                .entry(cell)
                .or_insert_with(|| OUT_OF_SCOPE_REASON.to_string());
        } else {
            self.reasons.remove(&cell);
        }
    }

    /// Commit a scoreboard entry for a cell and mark it done.
    pub fn commit(&mut self, entry: ScoreboardEntry) {
        let cell = entry.cell;
        self.scoreboard.entries.insert(cell, entry);
        self.states.insert(cell, CellState::Done);
        self.reasons.remove(&cell);
    }

    /// Number of cells explicitly marked out of scope.
    pub fn out_of_scope_count(&self) -> usize {
        self.out_of_scope().len()
    }

    /// Number of cells in the done state.
    pub fn done_count(&self) -> usize {
        self.states
            .values()
            .filter(|s| **s == CellState::Done)
            .count()
    }

    /// Number of cells that are [`CellState::Running`], [`CellState::Done`] or
    /// [`CellState::Failed`]. Out-of-scope cells are explicitly not measured.
    pub fn measured_count(&self) -> usize {
        self.states
            .values()
            .filter(|s| matches!(s, CellState::Running | CellState::Done | CellState::Failed))
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matrix_has_thirty_two_cells() {
        assert_eq!(AblationMatrix::all_cells().len(), TOTAL_CELLS);
    }

    #[test]
    fn control_and_full_are_distinct() {
        let cells = AblationMatrix::all_cells();
        let control = AblationCell {
            memory: Axis::Off,
            subagents: Axis::Off,
            repo_map: Axis::Off,
            compute: Axis::Off,
            cache: Axis::Off,
        };
        let full = AblationCell {
            memory: Axis::On,
            subagents: Axis::On,
            repo_map: Axis::On,
            compute: Axis::On,
            cache: Axis::On,
        };
        assert!(control.is_control());
        assert!(!control.is_full());
        assert!(full.is_full());
        assert!(!full.is_control());
        assert!(cells.contains(&control));
        assert!(cells.contains(&full));
    }

    #[test]
    fn scoreboard_from_json_round_trips() {
        let json = r#"[
            {"cell":{"memory":"On","subagents":"Off","repo_map":"On","compute":"Off","cache":"On"},"metric":"recall@10","value":0.87,"source":"contract/scoreboard.json"},
            {"cell":{"memory":"Off","subagents":"Off","repo_map":"Off","compute":"Off","cache":"Off"},"metric":"recall@10","value":0.62,"source":"contract/scoreboard.json"}
        ]"#;
        let sb = Scoreboard::from_json(json).unwrap();
        assert_eq!(sb.len(), 2);
    }

    #[test]
    fn matrix_commit_marks_done() {
        let mut m = AblationMatrix::default();
        let cell = AblationCell {
            memory: Axis::On,
            subagents: Axis::Off,
            repo_map: Axis::Off,
            compute: Axis::Off,
            cache: Axis::Off,
        };
        m.commit(ScoreboardEntry {
            cell,
            metric: "recall@10".to_string(),
            value: 0.75,
            source: "contract/scoreboard.json".to_string(),
        });
        assert_eq!(m.done_count(), 1);
        assert_eq!(m.states[&cell], CellState::Done);
        assert!(m.scoreboard.get(&cell).is_some());
    }

    #[test]
    fn default_matrix_marks_every_cell_out_of_scope_with_reason() {
        let m = AblationMatrix::default();
        assert_eq!(m.pending().len(), 0);
        assert_eq!(m.failed().len(), 0);
        assert_eq!(m.done_count(), 0);
        assert_eq!(m.out_of_scope().len(), TOTAL_CELLS);
        assert_eq!(m.measured_count(), 0);
        for cell in AblationMatrix::all_cells() {
            assert_eq!(m.states[&cell], CellState::OutOfScope);
            assert_eq!(m.reason(&cell), Some(OUT_OF_SCOPE_REASON));
        }
    }

    #[test]
    fn no_cells_are_committed_without_a_scoreboard() {
        assert_eq!(COMMITTED_CELLS, 0);
    }

    #[test]
    fn mark_out_of_scope_records_reason_and_clears_on_state_change() {
        let mut m = AblationMatrix::default();
        let cell = AblationCell {
            memory: Axis::On,
            subagents: Axis::Off,
            repo_map: Axis::Off,
            compute: Axis::Off,
            cache: Axis::Off,
        };
        m.mark_out_of_scope(cell, "requires provider key");
        assert_eq!(m.states[&cell], CellState::OutOfScope);
        assert_eq!(m.reason(&cell), Some("requires provider key"));
        assert_eq!(m.out_of_scope_count(), TOTAL_CELLS);

        // An empty reason falls back to the honest default.
        m.mark_out_of_scope(cell, "   ");
        assert_eq!(m.reason(&cell), Some(OUT_OF_SCOPE_REASON));

        m.set_state(cell, CellState::Failed);
        assert_eq!(m.reason(&cell), None);
        assert_eq!(m.failed(), vec![cell]);
        assert_eq!(m.out_of_scope_count(), TOTAL_CELLS - 1);

        m.set_state(cell, CellState::OutOfScope);
        // set_state back to OutOfScope fills the honest default reason.
        assert_eq!(m.reason(&cell), Some(OUT_OF_SCOPE_REASON));
    }

    #[test]
    fn commit_clears_out_of_scope_reason() {
        let mut m = AblationMatrix::default();
        let cell = AblationCell {
            memory: Axis::Off,
            subagents: Axis::Off,
            repo_map: Axis::Off,
            compute: Axis::Off,
            cache: Axis::Off,
        };
        m.commit(ScoreboardEntry {
            cell,
            metric: "recall@10".to_string(),
            value: 0.5,
            source: "scoreboard.json".to_string(),
        });
        assert_eq!(m.states[&cell], CellState::Done);
        assert_eq!(m.reason(&cell), None);
        assert_eq!(m.out_of_scope_count(), TOTAL_CELLS - 1);
        assert_eq!(m.measured_count(), 1);
    }

    #[test]
    fn reasons_round_trip_and_legacy_json_defaults_empty_reasons() {
        let mut m = AblationMatrix::default();
        let cell = AblationCell {
            memory: Axis::On,
            subagents: Axis::On,
            repo_map: Axis::Off,
            compute: Axis::Off,
            cache: Axis::Off,
        };
        m.mark_out_of_scope(cell, "needs live model");
        let json = serde_json::to_string(&m).unwrap();
        let back: AblationMatrix = serde_json::from_str(&json).unwrap();
        assert_eq!(back.reason(&cell), Some("needs live model"));

        let legacy = r#"{"states":{},"scoreboard":{"entries":{}}}"#;
        let old: AblationMatrix = serde_json::from_str(legacy).unwrap();
        assert!(old.reasons.is_empty());
        assert_eq!(old.measured_count(), 0);
    }

    #[test]
    fn cell_label_spells_every_axis() {
        let cell = AblationCell {
            memory: Axis::On,
            subagents: Axis::Off,
            repo_map: Axis::On,
            compute: Axis::Off,
            cache: Axis::On,
        };
        assert_eq!(cell.label(), "m=On s=Off r=On c=Off k=On");
    }
}
