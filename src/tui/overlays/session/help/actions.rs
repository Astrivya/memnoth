/// The exact text Ctrl+C puts on the clipboard for one binding row.
fn binding_copy_text(binding: &KeyBinding) -> String {
    let mut text = binding.key.clone();
    if !binding.action.is_empty() {
        text.push(' ');
        text.push_str(&binding.action);
    }
    if !binding.description.is_empty() {
        text.push_str(" — ");
        text.push_str(&binding.description);
    }
    text
}
