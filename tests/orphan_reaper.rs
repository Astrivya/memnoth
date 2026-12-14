//! Receipt tests for the MC-56 orphan reaper core.
//!
//! The module is included by path so this suite compiles and runs before
//! the library wiring lands. Once `orphan_reaper` is exported from the
//! library, this file can switch to `use memnoth::orphan_reaper::…` without
//! changing a test body. Every test reads the receipt returned by `run`,
//! because the receipt is the contract a caller actually sees.

#[path = "../src/orphan_reaper.rs"]
mod orphan_reaper;

use orphan_reaper::{Proc, SCHEMA, reap, run};
use serde_json::{Value, json};

fn args(procs: &[Proc], live_hosts: &[&str]) -> Value {
    json!({
        "procs": procs
            .iter()
            .map(|proc_| json!({
                "pid": proc_.pid,
                "owner_host": proc_.owner_host,
                "alive": proc_.alive,
            }))
            .collect::<Vec<Value>>(),
        "live_hosts": live_hosts,
    })
}

/// An alive process whose owner host is gone is reaped, named by pid.
#[test]
fn orphan_reaped_by_pid_named() {
    let procs = vec![Proc::new(4101, "host-gone", true)];
    let live_hosts = vec!["host-live".to_string()];
    assert_eq!(reap(&procs, &live_hosts), vec![4101]);
    let receipt = run(&args(&procs, &["host-live"])).expect("an orphan must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["kill_pids"], json!([4101]));
    assert_eq!(receipt["count"], json!(1));
    assert_eq!(receipt["considered"], json!(1));
    assert_eq!(receipt["decisions"][0]["pid"], json!(4101));
    assert_eq!(receipt["decisions"][0]["action"], json!("kill"));
}

/// A process owned by a live host is kept, never reaped.
#[test]
fn live_host_process_kept() {
    let procs = vec![Proc::new(4102, "host-live", true)];
    let live_hosts = vec!["host-live".to_string()];
    assert!(reap(&procs, &live_hosts).is_empty());
    let receipt =
        run(&args(&procs, &["host-live"])).expect("a live-host process must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["kill_pids"], json!([]));
    assert_eq!(receipt["count"], json!(0));
    assert_eq!(receipt["decisions"][0]["pid"], json!(4102));
    assert_eq!(receipt["decisions"][0]["action"], json!("keep"));
}

/// A dead process is not reaped, even when its owner host is gone.
#[test]
fn dead_process_not_reaped() {
    let procs = vec![Proc::new(4103, "host-gone", false)];
    let live_hosts = vec!["host-live".to_string()];
    assert!(reap(&procs, &live_hosts).is_empty());
    let receipt =
        run(&args(&procs, &["host-live"])).expect("a dead process must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["kill_pids"], json!([]));
    assert_eq!(receipt["count"], json!(0));
    assert_eq!(receipt["decisions"][0]["pid"], json!(4103));
    assert_eq!(receipt["decisions"][0]["action"], json!("keep"));
}
