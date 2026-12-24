use super::*;

/// The dropdown items are this projection, not a second list: same rows,
/// same order.
#[test]
fn the_dropdown_items_are_the_projection_rows() {
    let palette = palette_items();
    let rows = rows();
    assert!(!rows.is_empty(), "the registry walk found no rows at all");
    assert_eq!(
        palette.len(),
        rows.len(),
        "the dropdown items and the projection disagree about how many commands exist"
    );
    for (item, row) in palette.iter().zip(rows.iter()) {
        assert_eq!(item.command, row.command);
    }
}

/// The hint a surface shows is the registry's parameter, not a placeholder
/// somebody typed into a usage string.
#[test]
fn argument_hints_come_from_the_projection() {
    let mut checked = 0;
    for row in rows() {
        let Some(param) = row
            .params
            .iter()
            .find_map(|param| param.strip_suffix(" (required)"))
        else {
            continue;
        };
        checked += 1;
        assert_eq!(
            argument_hint(&format!("{} ", row.command)).as_deref(),
            Some(param),
            "{} advertises `{param}` but the hint disagrees",
            row.command
        );
    }
    assert!(
        checked > 0,
        "no row requires a parameter, so nothing was checked"
    );
}

/// The chip offered in the dropdown is the same chip help shows.

#[test]

fn palette_rows_carry_the_projection_chip() {
    let rows = rows();
    let palette = palette_items();
    assert_eq!(rows.len(), palette.len());
    for (row, item) in rows.iter().zip(palette.iter()) {
        assert!(
            item.description.ends_with(&row.chip()),
            "{} offers `{}` without its chip",
            item.command,
            item.description
        );
    }
}
