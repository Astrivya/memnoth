/// One cloud-admin row: every field the surface shares, in one place.
///
/// Eight parameters is the shape of the data — id, path, description, params,
/// danger, auth, one example and its siblings — and a struct here would only
/// move the same names to a call site. The table below reads better as rows.
#[allow(clippy::too_many_arguments)]
fn cloud_spec(
    id: &str,
    path: &[&str],
    description: &str,
    params: Vec<ParamSpec>,
    danger: DangerLevel,
    auth: AuthLevel,
    example: &str,
    related: &[&str],
) -> CommandSpec {
    let category = path.first().copied().unwrap_or("cloud").to_string();
    CommandSpec {
        id: id.into(),
        cli_path: path.iter().map(|word| (*word).to_string()).collect(),
        slash: SlashSpec {
            name: path.last().copied().unwrap_or(id).to_string(),
            palette: None,
            description: description.into(),
            long_description: None,
            params,
            overlay: if danger == DangerLevel::Destructive {
                OverlayType::Confirm
            } else {
                OverlayType::None
            },
            danger,
            auth,
            profile: None,
            categories: vec![category.clone()],
            aliases: vec![],
            hidden: false,
            deprecated: None,
            examples: vec![example.into()],
        },
        handler: id.replace('.', "_"),
        json_output: true,
        streaming: false,
        timeout_secs: None,
        min_version: None,
        tags: vec![category],
        related: related.iter().map(|word| (*word).to_string()).collect(),
    }
}
/// A flag that takes a whole number and has no default: absent is not zero.
fn integer_flag(name: &str, description: &str) -> ParamSpec {
    ParamSpec {
        name: name.into(),
        description: description.into(),
        param_type: ParamType::Integer {
            min: Some(1),
            max: None,
        },
        required: false,
        default: None,
        short: None,
        long: None,
        env: None,
        positional: false,
        position: None,
        hidden: false,
        deprecated: None,
    }
}
