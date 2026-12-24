//! Self-update mechanism with signature verification, atomic swap, and passive checks.

use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, Duration, Utc};
use dirs::home_dir;
use minisign_verify::{PublicKey, Signature};
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_with::{DisplayFromStr, serde_as};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process;
use thiserror::Error;
#[cfg(test)]
mod channel_tag_tests;
#[cfg(test)]
mod rollback_tests;
#[cfg(all(test, windows))]
mod windows_place_tests {
    use super::*;

    fn dirs(tag: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("memnoth-place-{tag}-{}", process::id()));
        let _ = fs::remove_dir_all(&root);
        let source_dir = root.join("source");
        let install_dir = root.join("install");
        fs::create_dir_all(&source_dir).expect("source dir");
        fs::create_dir_all(&install_dir).expect("install dir");
        (source_dir, install_dir)
    }

    #[test]
    fn a_staged_file_lands_at_the_destination_without_leaving_a_temp_name() {
        let (source_dir, install_dir) = dirs("ok");
        let source = source_dir.join("memnoth.exe");
        let destination = install_dir.join("memnoth.exe");
        fs::write(&source, b"new build").expect("write source");

        windows_place(&source, &destination).expect("place across directories");

        assert_eq!(
            fs::read(&destination).expect("read destination"),
            b"new build"
        );
        let leftovers: Vec<_> = fs::read_dir(&install_dir)
            .expect("read install dir")
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".new-"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "staging file was left behind: {leftovers:?}"
        );
        let _ = fs::remove_dir_all(source_dir.parent().expect("root"));
    }

    #[test]
    fn a_failed_stage_never_touches_an_existing_install() {
        let (source_dir, install_dir) = dirs("failure");
        let source = source_dir.join("memnoth.exe");
        let destination = install_dir.join("memnoth.exe");
        fs::write(&destination, b"old build").expect("write destination");

        windows_place(&source, &destination).expect_err("missing source must fail");

        assert_eq!(
            fs::read(&destination).expect("destination intact"),
            b"old build"
        );
        let _ = fs::remove_dir_all(source_dir.parent().expect("root"));
    }
}
#[cfg(test)]
mod tests;

include!("core.rs");
include!("model.rs");
include!("ops.rs");
include!("view.rs");
