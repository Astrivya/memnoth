use super::*;

#[test]
fn every_chip_resolves_to_a_table_row_and_a_unique_key() {
    for tab in DirectoryTab::ALL {
        let chips = chips(tab, true);
        assert!(!chips.is_empty(), "{tab:?} has no chips");
        let mut keys = std::collections::HashSet::new();
        for chip in chips {
            assert!(keys.insert(chip.key), "{tab:?} binds {:?} twice", chip.key);
            if let Some((command, usage)) = chip.command() {
                assert!(
                    table(tab)
                        .iter()
                        .any(|action| action.command == command && action.usage == usage),
                    "{tab:?} chip {:?} names {:?} which is not in the table",
                    chip.label,
                    command
                );
            }
        }
    }
}

#[test]
fn object_chips_disable_without_a_selection() {
    let none = chips(DirectoryTab::Projects, false);
    let use_chip = none
        .iter()
        .find(|chip| chip.label == "use for chat")
        .expect("use chip");
    assert!(!use_chip.enabled);
    assert_eq!(use_chip.disabled, "select a row first");

    let some = chips(DirectoryTab::Projects, true);
    assert!(some.iter().all(|chip| chip.enabled));
}
