/// Coarse grouping of the roster. A run waiting on a person is still active,
/// and a stopped or failed run is no longer one the person can steer.
fn run_group(status: AgentStatus) -> &'static str {
    match status {
        AgentStatus::Running | AgentStatus::Starting | AgentStatus::Waiting => "Active",
        AgentStatus::Done
        | AgentStatus::Failed
        | AgentStatus::Killed
        | AgentStatus::Orphaned
        | AgentStatus::Parked => "Finished",
    }
}
