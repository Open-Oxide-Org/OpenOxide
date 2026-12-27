//! The `.env` dialect every deployment reads, and the credentials built beside it.

use std::collections::BTreeMap;

use app::services::deploy::{EnvFile, RegistryLogin, RepositoryAuth, named_env_values};
use os::docker::core::Cpu;
use os::docker::core::types::ImageRef;
use os::git::GitRemote;
use proptest::prelude::*;

const PEM: &str = "-----BEGIN PRIVATE KEY-----\nMIIBVgIBADANBgkqhkiG9w0BAQEFAASCAUAwggE8\nq2VjcmV0a2V5bGluZQ==\n-----END PRIVATE KEY-----";

fn pairs(text: &str) -> BTreeMap<String, String> {
    EnvFile::parse(text).pairs()
}

#[test]
fn quotes_comments_and_escapes() {
    let env = pairs(concat!(
        "A=\"hello\" # comment\n",
        "B='it''s'\n",
        "C=plain # note\n",
        "D=pa$$w\n",
        "E=\"${HOME}/x\"\n",
        "F=\"a\\nb \\\"c\\\" \\\\ \\d\"\n",
        "G='a\\nb'\n",
        "H='it\\'s'\n",
        "export I=a=b\r\n",
        "J=\"abc\"def\n",
        "K='C:\\'\n",
        "L=\n",
        "# M=commented\n",
        "=skipped\n",
    ));
    let expected = [
        ("A", "hello"),
        ("B", "it''s"),
        ("C", "plain"),
        ("D", "pa$$w"),
        ("E", "${HOME}/x"),
        ("F", "a\nb \"c\" \\ \\d"),
        ("G", "a\\nb"),
        ("H", "it's"),
        ("I", "a=b"),
        ("J", "\"abc\"def"),
        ("K", "C:\\"),
        ("L", ""),
    ];
    assert_eq!(env, expected.map(|(k, v)| (k.to_string(), v.to_string())).into());
}

#[test]
fn a_pem_stays_one_value_quoted_or_not() {
    for text in [
        format!("KEY=\"{PEM}\"\nAFTER=1"),
        format!("KEY='{PEM}' # c\nAFTER=1"),
        format!("KEY={PEM}\nAFTER=1"),
    ] {
        let env = pairs(&text);
        assert_eq!(env.len(), 2, "{env:?}");
        assert_eq!(env["KEY"], PEM);
        assert_eq!(env["AFTER"], "1");
    }
}

#[test]
fn every_line_of_a_multiline_secret_is_masked() {
    for text in [
        format!("TLS=\"{PEM}\""),
        format!("TLS={PEM}"),
        format!("KEY=\"{}\"", PEM.replace('\n', "\\n")),
    ] {
        let secrets = EnvFile::parse(&text).secrets();
        for line in PEM.lines() {
            assert!(secrets.iter().any(|secret| secret == line), "{line} in {secrets:?}");
        }
    }
}

#[test]
fn an_unclosed_value_hides_what_follows_from_names_but_not_from_deploys() {
    let text = "OK=1\nKEY=\"-----BEGIN KEY-----\nc2VjcmV0bGluZQ=\nAFTER=1";
    assert_eq!(named_env_values(text).keys().collect::<Vec<_>>(), ["KEY", "OK"]);
    assert_eq!(pairs(text)["AFTER"], "1");
    assert!(
        EnvFile::parse(text)
            .secrets()
            .iter()
            .any(|secret| secret == "c2VjcmV0bGluZQ=")
    );
}

#[test]
fn short_harmless_values_are_left_readable() {
    assert_eq!(EnvFile::parse("DEBUG=true\nTOKEN=abc").secrets(), ["abc"]);
}

#[test]
fn credentials_are_redacted_when_printed() {
    let login = RegistryLogin::new("https://index.docker.io/v1/", "u", "hunter2-password");
    assert_eq!(login.host, "docker.io");
    assert_eq!(login.qualify("app:1"), "docker.io/app:1");
    assert_eq!(login.password.expose(), "hunter2-password");
    assert!(!format!("{:?}", login.password).contains("hunter2"));

    let auth = RepositoryAuth::Token {
        url: "https://u:sekret@h.io/a".into(),
        token: "x:sekret".into(),
    };
    assert!(!format!("{auth:?}").contains("sekret"));
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn parsers_never_panic(text in "\\PC{0,80}|[A-Za-z0-9 =\"'\\\\#:/@.\\[\\]\n-]{0,80}") {
        let env = EnvFile::parse(&text);
        env.named();
        env.secrets();
        let _ = text.parse::<ImageRef>();
        let _ = text.parse::<GitRemote>();
        let _ = text.parse::<Cpu>();
    }

    #[test]
    fn a_vault_quoted_secret_reads_back_exactly(secret in "[ -~]{0,40}", next in "[a-z]{0,8}") {
        let written = format!("A='{}'\nB='{next}'", secret.replace('\'', "\\'"));
        // A backslash before a quote is the one thing the vault's spelling cannot express.
        prop_assume!(!secret.contains("\\'"));
        let env = pairs(&written);
        prop_assert_eq!(&env["A"], &secret);
        prop_assert_eq!(&env["B"], &next);
    }

    #[test]
    fn a_double_quoted_value_round_trips(value in "[ -~\n\t]{0,60}") {
        let written = value.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\t', "\\t");
        prop_assert_eq!(&pairs(&format!("A=\"{written}\""))["A"], &value);
    }

    #[test]
    fn a_positive_cpu_limit_never_prints_as_zero(cores in 1e-9f64..64.0) {
        prop_assert!(Cpu::cores(cores).to_string().parse::<f64>().unwrap() > 0.0);
    }
}
