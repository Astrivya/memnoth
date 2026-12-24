use super::Channel;

#[test]
fn a_plain_version_tag_is_stable() {
    assert_eq!(Channel::for_tag("v0.1.0"), Channel::Stable);
    assert_eq!(Channel::for_tag("v1.2.3"), Channel::Stable);
}

#[test]
fn prerelease_suffixes_are_beta() {
    assert_eq!(Channel::for_tag("v0.1.0-beta.2"), Channel::Beta);
    assert_eq!(Channel::for_tag("v1.0.0-rc.1"), Channel::Beta);
    assert_eq!(Channel::for_tag("v1.0.0-alpha.1"), Channel::Beta);
}

#[test]
fn nightly_tags_are_nightly() {
    assert_eq!(Channel::for_tag("nightly-20261114"), Channel::Nightly);
    assert_eq!(Channel::for_tag("v0.2.0-nightly.7"), Channel::Nightly);
}

#[test]
fn only_stable_is_not_a_prerelease() {
    assert!(!Channel::Stable.is_prerelease());
    assert!(Channel::Beta.is_prerelease());
    assert!(Channel::Nightly.is_prerelease());
}

#[test]
fn every_channel_round_trips_through_its_name() {
    for channel in [Channel::Stable, Channel::Beta, Channel::Nightly] {
        assert_eq!(Channel::parse(channel.dist_subdir()).ok(), Some(channel));
    }
}
