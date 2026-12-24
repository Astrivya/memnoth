/// Helper: optional integer parameter.
pub trait ParamSpecIntegerExt {
    /// An optional integer argument that defaults to `default`.
    fn integer_opt(
        name: impl Into<String>,
        description: impl Into<String>,
        default: usize,
    ) -> ParamSpec;
}
impl ParamSpecIntegerExt for ParamSpec {
    fn integer_opt(
        name: impl Into<String>,
        description: impl Into<String>,
        default: usize,
    ) -> ParamSpec {
        ParamSpec {
            name: name.into(),
            description: description.into(),
            param_type: ParamType::Integer {
                min: None,
                max: None,
            },
            required: false,
            default: Some(serde_json::Value::Number(default.into())),
            short: None,
            long: None,
            env: None,
            positional: false,
            position: None,
            hidden: false,
            deprecated: None,
        }
    }
}
/// Helper: optional JSON parameter.
pub trait ParamSpecJsonOptExt {
    /// An optional argument holding a JSON object.
    fn json_opt(name: impl Into<String>, description: impl Into<String>) -> ParamSpec;
}
impl ParamSpecJsonOptExt for ParamSpec {
    fn json_opt(name: impl Into<String>, description: impl Into<String>) -> ParamSpec {
        ParamSpec {
            name: name.into(),
            description: description.into(),
            param_type: ParamType::Json,
            required: false,
            default: Some(serde_json::json!({})),
            short: None,
            long: None,
            env: None,
            positional: false,
            position: None,
            hidden: false,
            deprecated: None,
        }
    }
}
