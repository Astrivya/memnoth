//! The resource templates this server advertises.
//!
//! Definitions, not data: they are served before any workspace is open, because a host that
//! cannot discover a template cannot ask for one. The reader for each template lives with the
//! subsystem it belongs to (`symbol_resource` for `kg://`), so a template and its answer are
//! never more than one file apart.

use serde_json::{Value, json};

use crate::symbol_resource;

pub(crate) fn all() -> Vec<Value> {
    vec![
        json!({
            "uriTemplate": "mem://entity/{id}",
            "name": "Entity page",
            "description": "One entity with its current observations and outgoing relations; id is the numeric entity id",
            "mimeType": "application/json",
        }),
        json!({
            "uriTemplate": "mem://related/{id}?hops=n",
            "name": "Related graph walk",
            "description": "Typed-relation edges within n hops of an entity (hops optional, default 1, max 3)",
            "mimeType": "application/json",
        }),
        symbol_resource::template(),
    ]
}

/// Render resource template names as a stable, line-oriented summary.
///
/// The first line is `templates=<n>`; every name then follows on its own line
/// in input order. An empty slice renders exactly `templates=0`. Pure and
/// deterministic: no IO, no sorting, no dedup.
pub(crate) fn render_resource_templates(names: &[String]) -> String {
    let mut out = format!("templates={}", names.len());
    for name in names {
        out.push('\n');
        out.push_str(name);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_resource_templates_is_exact_and_ordered() {
        let names = vec![
            "mem://entity/{id}".to_string(),
            "Related graph walk".to_string(),
            "kg://symbol/{path}".to_string(),
        ];
        assert_eq!(
            render_resource_templates(&names),
            "templates=3\nmem://entity/{id}\nRelated graph walk\nkg://symbol/{path}"
        );
    }

    #[test]
    fn render_resource_templates_empty_is_zero() {
        assert_eq!(render_resource_templates(&[]), "templates=0");
        assert_eq!(render_resource_templates(&Vec::new()), "templates=0");
    }
}
