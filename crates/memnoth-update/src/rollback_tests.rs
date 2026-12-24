use super::*;

fn temp_exe(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("memnoth-rollback-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("temp dir");
    dir.join("memnoth.exe")
}

#[test]
fn a_rollback_without_a_backup_says_so() {
    let exe = temp_exe("missing");
    fs::write(&exe, b"current").expect("write current");
    let error = rollback_binary(&exe).expect_err("no backup exists");
    assert!(
        error.to_string().contains("nothing to roll back to"),
        "{error}"
    );
    let _ = fs::remove_dir_all(exe.parent().expect("parent"));
}

#[cfg(unix)]
#[test]
fn a_rollback_restores_the_server_with_the_cli() {
    let exe = temp_exe("restore-both");
    let server = mcp_binary_path(&exe);
    fs::write(&exe, b"new cli").expect("write cli");
    fs::write(&server, b"new server").expect("write server");
    fs::write(backup_path(&exe), b"old cli").expect("cli backup");
    fs::write(backup_path(&server), b"old server").expect("server backup");

    let restored = rollback_install(&exe).expect("rollback both components");
    assert_eq!(
        restored.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
        ["cli", "mcp"]
    );
    assert_eq!(fs::read(&exe).expect("restored cli"), b"old cli");
    assert_eq!(fs::read(&server).expect("restored server"), b"old server");
    let _ = fs::remove_dir_all(exe.parent().expect("parent"));
}

#[test]
fn a_rollback_restores_the_previous_binary() {
    let exe = temp_exe("restore");
    fs::write(&exe, b"new").expect("write new");
    fs::write(backup_path(&exe), b"old").expect("write backup");

    rollback_binary(&exe).expect("rollback");

    assert_eq!(fs::read(&exe).expect("read restored"), b"old");
    let _ = fs::remove_dir_all(exe.parent().expect("parent"));
}
