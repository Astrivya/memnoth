use super::*;

#[test]
fn discover_client_info_reads_the_host_name_without_inventing_one() {
    let params = json!({
        "clientInfo": { "name": "cursor", "version": "2.1.0" }
    });
    assert_eq!(
        discover_client_info(&params),
        Some(("cursor".to_string(), "2.1.0".to_string()))
    );
    assert_eq!(
        discover_client_info(&json!({"clientInfo": {"version": "1"}})),
        Some(("unknown".to_string(), "1".to_string()))
    );
    assert_eq!(discover_client_info(&json!({})), None);
}
