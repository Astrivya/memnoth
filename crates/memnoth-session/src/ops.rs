/// A session id: the creation millisecond, then 128 bits of operating-system
/// randomness as lowercase hex.
///
/// The timestamp prefix keeps ids sortable by creation and filename-safe,
/// which is what the session picker needs. The suffix replaces the pid that
/// used to follow the timestamp: a pid is knowable and repeats at the same
/// millisecond in one process, so ids built from it were predictable and
/// could collide. Sixteen random bytes make a same-millisecond id distinct
/// and not guessable from the creation time.
///
/// Randomness comes from `getrandom`, already a workspace dependency for
/// nonce and key material, so no new crate enters the lockfile. If the
/// operating-system source is unavailable this panics rather than falling
/// back to a predictable id; that matches the failure mode of the other id
/// generators in the workspace and is preferable to minting a guessable one.
fn new_session_id(created_ms: i64) -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)
        .expect("operating system random source unavailable for a session id");
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut suffix = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        suffix.push(HEX[(byte >> 4) as usize] as char);
        suffix.push(HEX[(byte & 0x0f) as usize] as char);
    }
    format!("{created_ms}-{suffix}")
}
/// Load only the compaction loss rows from the session file at `path`, in
/// append order.
///
/// For a caller that wants the loss chain without taking the whole session:
/// the file is read exactly as [`Session::load`] reads it, so a missing,
/// malformed or newer-than-supported file fails the same way here. A file
/// written before `CompactionLossRow` rows existed (format v7) yields an
/// empty vec, not an error.
pub fn load_loss_records(path: &Path) -> Result<Vec<CompactionLossRow>> {
    Ok(Session::load(path)?.compaction_losses().to_vec())
}
