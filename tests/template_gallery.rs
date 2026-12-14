//! F77: three guarantees of the template-gallery receipt.
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Every test also reads the receipt returned by `run`,
//! because the receipt is the contract a caller actually sees.

#[path = "../src/template_gallery.rs"]
mod template_gallery;

use serde_json::{Value, json};
use template_gallery::{SCHEMA, Template, forks, instantiate, run};

#[test]
fn substitution_is_exact() {
    let template = Template {
        id: "welcome".to_string(),
        body: "Hello {{name}}, order {{order}} for {{name}}.".to_string(),
    };
    let vars = vec![
        ("name".to_string(), "Ada".to_string()),
        ("order".to_string(), "42".to_string()),
    ];
    assert_eq!(
        instantiate(&template, &vars),
        "Hello Ada, order 42 for Ada."
    );

    let receipt = run(&json!({
        "action": "instantiate",
        "template": { "id": template.id, "body": template.body },
        "vars": { "name": "Ada", "order": "42" },
    }))
    .expect("instantiate receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["action"], json!("instantiate"));
    assert_eq!(receipt["id"], json!("welcome"));
    assert_eq!(receipt["rendered"], json!("Hello Ada, order 42 for Ada."));
    assert_eq!(receipt["missing"], json!([]));
}

#[test]
fn missing_var_stays_visible_not_invented() {
    let template = Template::new("ticket", "Hi {{name}}, ticket {{ticket}}.");
    let vars = vec![("name".to_string(), "Ada".to_string())];
    let rendered = instantiate(&template, &vars);
    assert_eq!(rendered, "Hi Ada, ticket {{ticket}}.");
    assert!(
        rendered.contains("{{ticket}}"),
        "the unsupplied placeholder must stay visible: {rendered}"
    );

    let receipt = run(&json!({
        "template": { "id": template.id, "body": template.body },
        "vars": { "name": "Ada" },
    }))
    .expect("instantiate receipt");
    assert_eq!(receipt["rendered"], json!("Hi Ada, ticket {{ticket}}."));
    assert_eq!(receipt["missing"], json!(["ticket"]));
}

#[test]
fn second_instantiation_is_counted_as_a_fork() {
    let templates = vec![
        Template::new("welcome", "Hello {{name}}."),
        Template::new("reminder", "Remember {{thing}}."),
    ];
    let once = vec!["welcome".to_string(), "reminder".to_string()];
    assert!(
        forks(&templates, &once).is_empty(),
        "one instantiation each is not yet a fork"
    );

    let twice = vec![
        "welcome".to_string(),
        "reminder".to_string(),
        "welcome".to_string(),
        "unknown".to_string(),
        "unknown".to_string(),
    ];
    assert_eq!(forks(&templates, &twice), vec!["welcome".to_string()]);

    let receipt: Value = run(&json!({
        "action": "forks",
        "templates": [
            { "id": "welcome", "body": "Hello {{name}}." },
            { "id": "reminder", "body": "Remember {{thing}}." },
        ],
        "used": twice,
    }))
    .expect("forks receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["action"], json!("forks"));
    assert_eq!(receipt["forks"], json!(["welcome"]));
    assert_eq!(receipt["counts"]["welcome"], json!(2));
    assert_eq!(receipt["counts"]["reminder"], json!(1));
    assert_eq!(receipt["used_count"], json!(5));
}
