/// The local-only claim on the key screen, kept as an exact string so a styling
/// change cannot quietly soften it.
fn key_explanation(done: bool) -> &'static str {
    if done {
        "The response that carries the secret is in this box, and nowhere else."
    } else {
        "Only what you type is sent; an empty field means the server's default."
    }
}
