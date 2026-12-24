/// Remove a stale socket file at `path` before binding (no-op on TCP).
pub fn remove_stale_socket(_path: &Path) -> Result<()> {
    Ok(())
}
/// Resolve a path to a SocketAddr.
///
/// Without Unix-domain sockets the path is the *name* of a loopback endpoint, so
/// the port must be derived from the whole path: a stable hash means a client
/// connecting to a path finds the server that bound it, and two different paths
/// (two workspaces, two concurrent tests) cannot land on the same endpoint.
/// Taking the leading digits of the path would do the opposite — every path in
/// one process shares a pid and therefore a port.
fn resolve_addr(path: &Path) -> Result<SocketAddr> {
    // FNV-1a: stable across processes and toolchains, which `DefaultHasher` is not.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in path.to_string_lossy().as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let port = 20_000 + (hash % 40_000) as u16;
    let ip: std::net::IpAddr = "127.0.0.1".parse().expect("loopback literal");
    Ok(SocketAddr::new(ip, port))
}
