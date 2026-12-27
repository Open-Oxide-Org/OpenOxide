use oxos::docker::core::types::{
    ContainerState, Cpu, HealthState, ImageRef, ImageRefError, Memory, NetworkName, Readiness, VolumeName,
    registry_prefix,
};
use oxos::docker::handles::RestartPolicy;
use oxos::git::types::GitAuth;
use oxos::git::{GitRemote, GitScheme};

fn image(reference: &str) -> ImageRef {
    reference.parse().unwrap()
}

#[test]
fn image_references_split_into_their_parts() {
    let digest = format!("sha256:{}", "a".repeat(64));
    let full = image(&format!("registry.example.com:5000/team/app:1.2@{digest}"));
    assert_eq!(full.registry.as_deref(), Some("registry.example.com:5000"));
    assert_eq!(full.repository, "team/app");
    assert_eq!(full.tag.as_deref(), Some("1.2"));
    assert_eq!(full.digest.as_deref(), Some(digest.as_str()));
    assert_eq!(
        full.to_string(),
        format!("registry.example.com:5000/team/app:1.2@{digest}")
    );

    for reference in [
        "nginx",
        "library/nginx:1.27-alpine",
        "localhost/a__b/c---d:_x",
        "[::1]:5000/app",
    ] {
        assert_eq!(image(reference).to_string(), reference);
    }
    assert_eq!(image("team/app").registry, None);
}

#[test]
fn broken_image_references_are_refused() {
    use ImageRefError as E;

    for (reference, error) in [
        ("", E::Empty),
        ("-v", E::Repository),
        ("ng inx", E::Repository),
        ("Nginx", E::Repository),
        ("app/", E::Repository),
        ("index.docker.io/v1//app", E::Repository),
        ("https://ghcr.io/a", E::Repository),
        ("app:", E::Tag),
        ("app:-1", E::Tag),
        ("app@sha256:short", E::Digest),
        ("-bad.io/app", E::Registry),
    ] {
        assert_eq!(reference.parse::<ImageRef>(), Err(error), "{reference}");
    }
}

#[test]
fn docker_hub_addresses_lose_their_api_path() {
    for url in [
        "https://index.docker.io/v1/",
        "docker.io",
        "http://registry-1.docker.io/v2/",
    ] {
        assert_eq!(registry_prefix(url), "docker.io", "{url}");
    }
    assert_eq!(registry_prefix("index.docker.io/acme/"), "docker.io/acme");
    assert_eq!(registry_prefix("https://ghcr.io/acme/"), "ghcr.io/acme");
}

#[test]
fn a_small_cpu_limit_never_prints_as_unlimited() {
    for (cores, shown) in [(0.004, "0.004"), (0.5, "0.50"), (2.0, "2.00"), (1.125, "1.125")] {
        assert_eq!(cores.to_string().parse::<Cpu>().unwrap().to_string(), shown);
    }
    assert_eq!(Cpu::cores(1e-12).to_string(), "0.000000001");
    for refused in ["0", "-1", "nan", "inf", "", "1e-12"] {
        assert!(refused.parse::<Cpu>().is_err(), "{refused}");
    }
}

#[test]
fn memory_reads_dockers_spelling() {
    for (text, bytes) in [("512m", 512 << 20), (" 1.5GB ", 3 << 29), ("100", 100), ("4kib", 4096)] {
        assert_eq!(text.parse::<Memory>().unwrap().as_bytes(), bytes, "{text}");
    }
    for refused in ["0", "-1g", "m", "1t", "0.1", "", "1e40g"] {
        assert!(refused.parse::<Memory>().is_err(), "{refused}");
    }
}

#[test]
fn a_container_is_judged_by_state_restarts_and_health() {
    let judge = |state: &str, restarts, health: &str| {
        Readiness::of(
            state.parse::<ContainerState>().unwrap(),
            restarts,
            health.parse::<HealthState>().unwrap(),
        )
    };
    assert_eq!(judge("running", 0, "healthy"), Readiness::Healthy);
    assert_eq!(judge("running", 0, ""), Readiness::Running);
    assert_eq!(judge("running", 0, "starting"), Readiness::Starting);
    assert_eq!(judge("created", 0, ""), Readiness::Starting);
    assert_eq!(judge("running", 1, "healthy"), Readiness::Failed);
    assert_eq!(judge("running", 0, "unhealthy"), Readiness::Failed);
    assert_eq!(judge("exited", 0, ""), Readiness::Failed);
}

#[test]
fn volume_network_and_restart_names_are_checked() {
    assert_eq!("app_data".parse::<VolumeName>().unwrap().as_str(), "app_data");
    assert!("a".parse::<VolumeName>().is_err());
    assert!("/var/data".parse::<VolumeName>().is_err());
    assert!("a".parse::<NetworkName>().is_ok());
    assert!("-net".parse::<NetworkName>().is_err());

    for policy in ["no", "always", "unless-stopped", "on-failure:5"] {
        assert_eq!(policy.parse::<RestartPolicy>().unwrap().to_string(), policy);
    }
    assert_eq!("on-failure".parse(), Ok(RestartPolicy::OnFailure(0)));
    for refused in ["", "sometimes", "on-failure:", "on-failure:-1"] {
        assert!(refused.parse::<RestartPolicy>().is_err(), "{refused}");
    }
}

#[test]
fn git_remotes_are_read_without_their_credentials() {
    let remote = |url: &str| url.parse::<GitRemote>().unwrap();

    let upper = remote("HTTPS://user:secret@H.io:2222/Acme/Shop.git");
    assert_eq!(upper.scheme, GitScheme::Https);
    assert_eq!(upper.authority(), "h.io:2222");
    assert_eq!(upper.path, "Acme/Shop.git");
    assert!(!format!("{upper:?}").contains("secret"));

    assert_eq!(remote("https://h.io:443/a").authority(), "h.io");
    assert_eq!(remote("ssh://git@h.io:2222/a/b").port, Some(2222));
    let shorthand = remote("git@h.io:2222/b");
    assert_eq!(
        (shorthand.scheme, shorthand.port, shorthand.path.as_str()),
        (GitScheme::Ssh, None, "2222/b")
    );
    assert_eq!(remote("http://[::1]:3000/a").authority(), "[::1]:3000");
    assert_eq!(remote("http://[::1]/a").port, None);

    for refused in ["", "h.io/a/b", "file:///srv/a", "https:///a", "https://h.io:port/a"] {
        assert!(refused.parse::<GitRemote>().is_err(), "{refused}");
    }
}

#[test]
fn a_git_token_is_never_printed() {
    assert_eq!(
        format!("{:?}", GitAuth::Token("ghp_secret".into())),
        "Token([REDACTED])"
    );
}
