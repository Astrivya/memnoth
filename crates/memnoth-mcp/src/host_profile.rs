//! Generic host profile shapes: a caller-supplied shape identifier
//! resolved to the format of a server-list config.
//!
//! Two shapes are recognised, the two registration formats a later slice
//! can write without a per-host table:
//!
//! * `json-servers` — a JSON document holding a servers object, in a file
//!   named `mcp.json`.
//! * `toml` — a TOML document holding one table per server, in a file
//!   named `config.toml`.
//!
//! Names are caller-supplied strings only: this module stores the name it
//! was given (trimmed) and never resolves it against a built-in list of
//! names, so a caller in a later slice passes its own identifier through
//! unchanged. A blank identifier, and one that is neither shape, both
//! resolve to `None`.
//!
//! Config path templates carry a `{config_dir}` placeholder and are
//! deliberately unresolved: choosing a real directory is a later slice's
//! job, and inventing one here would bake a layout into the pure core.

/// How a registered entry reaches the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Transport {
    /// The host launches a local process.
    Stdio,
    /// The host connects to a URL.
    Http,
}

/// The generic shape of a host's server-list config.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HostProfileKind {
    /// A JSON document holding a servers object (`mcp.json`).
    JsonServers,
    /// A TOML document holding one table per server (`config.toml`).
    Toml,
}

impl HostProfileKind {
    /// The identifier [`profile_for`] accepts for this shape.
    pub fn name(self) -> &'static str {
        match self {
            Self::JsonServers => "json-servers",
            Self::Toml => "toml",
        }
    }

    /// Resolve a caller-supplied shape identifier to its kind.
    ///
    /// Matching trims surrounding whitespace and ignores ASCII case,
    /// mirroring the name parsing of the existing client registry.
    /// Anything else — blank included — is `None`.
    pub fn from_name(name: &str) -> Option<Self> {
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        if name.eq_ignore_ascii_case(Self::JsonServers.name()) {
            Some(Self::JsonServers)
        } else if name.eq_ignore_ascii_case(Self::Toml.name()) {
            Some(Self::Toml)
        } else {
            None
        }
    }
}

/// A resolved generic host profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostProfile {
    /// The caller-supplied name, trimmed. Slice 1 passes the shape
    /// identifier through unchanged apart from that trim.
    pub name: String,
    /// The generic shape this profile uses.
    pub kind: HostProfileKind,
    /// Unresolved config path template for this shape.
    pub config_paths_template: String,
    /// How an entry with this profile reaches the server.
    pub transport: Transport,
    /// Env var naming an alternate config directory, when a shape has one.
    pub env_override: Option<String>,
}

/// Resolve `name` to a generic [`HostProfile`].
///
/// `name` is a shape identifier (`json-servers` or `toml`, see
/// [`HostProfileKind::name`]); surrounding whitespace is trimmed and ASCII
/// case is ignored for matching, while the stored [`HostProfile::name`]
/// keeps the caller's trimmed spelling. Blank and unknown identifiers
/// return `None`. Both shapes default to [`Transport::Stdio`] with no env
/// override: a template names a local config file, and no directory
/// override is invented for a generic shape.
pub fn profile_for(name: &str) -> Option<HostProfile> {
    let kind = HostProfileKind::from_name(name)?;
    let config_paths_template = match kind {
        HostProfileKind::JsonServers => "{config_dir}/mcp.json",
        HostProfileKind::Toml => "{config_dir}/config.toml",
    };
    Some(HostProfile {
        name: name.trim().to_string(),
        kind,
        config_paths_template: config_paths_template.to_string(),
        transport: Transport::Stdio,
        env_override: None,
    })
}

/// Render `profile` as a single line of text.
///
/// The line is `host <name> kind=<kind> config=<template>
/// transport=<transport>`, with ` env=<var>` appended only when
/// [`HostProfile::env_override`] is `Some`.
pub fn render_profile_text(profile: &HostProfile) -> String {
    let transport = match profile.transport {
        Transport::Stdio => "stdio",
        Transport::Http => "http",
    };
    let mut text = format!(
        "host {} kind={} config={} transport={}",
        profile.name,
        profile.kind.name(),
        profile.config_paths_template,
        transport
    );
    if let Some(env) = &profile.env_override {
        text.push_str(&format!(" env={env}"));
    }
    text
}

/// Render `profiles` as text: one line per profile, in order, separated by
/// newlines.
///
/// Each line comes from [`render_profile_text`], so the per-profile format
/// stays in one place. An empty slice renders as the single line
/// `no profiles`.
pub fn render_profiles_text(profiles: &[HostProfile]) -> String {
    if profiles.is_empty() {
        return "no profiles".to_string();
    }
    profiles
        .iter()
        .map(render_profile_text)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_json_servers_profile_text_exactly() {
        let profile = profile_for("json-servers").expect("json-servers profile");
        assert_eq!(
            render_profile_text(&profile),
            "host json-servers kind=json-servers config={config_dir}/mcp.json transport=stdio"
        );
    }

    #[test]
    fn renders_toml_profile_text_exactly() {
        let profile = profile_for("toml").expect("toml profile");
        assert_eq!(
            render_profile_text(&profile),
            "host toml kind=toml config={config_dir}/config.toml transport=stdio"
        );
    }

    #[test]
    fn renders_env_suffix_for_hand_built_profile() {
        let profile = HostProfile {
            name: "alpha-host".to_string(),
            kind: HostProfileKind::Toml,
            config_paths_template: "{config_dir}/config.toml".to_string(),
            transport: Transport::Http,
            env_override: Some("EXAMPLE_CONFIG_DIR".to_string()),
        };
        assert_eq!(
            render_profile_text(&profile),
            "host alpha-host kind=toml config={config_dir}/config.toml transport=http env=EXAMPLE_CONFIG_DIR"
        );
    }

    #[test]
    fn renders_two_profiles_one_line_each() {
        let profiles = vec![
            profile_for("json-servers").expect("json-servers profile"),
            profile_for("toml").expect("toml profile"),
        ];
        assert_eq!(
            render_profiles_text(&profiles),
            "host json-servers kind=json-servers config={config_dir}/mcp.json transport=stdio\nhost toml kind=toml config={config_dir}/config.toml transport=stdio"
        );
    }

    #[test]
    fn renders_empty_profiles_as_no_profiles() {
        assert_eq!(render_profiles_text(&[]), "no profiles");
    }
}
