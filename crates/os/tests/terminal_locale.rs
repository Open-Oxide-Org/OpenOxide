//! Interactive terminals get a UTF-8 locale without replacing one that is already configured.

#[path = "common/fake_docker.rs"]
mod fake_docker;

use fake_docker::FakeExec;
use oxos::docker::DockerCli;
use oxos::env::locale::{
    DEFAULT_LOCALE, LocaleVar, TerminalProgram, default_lang_command, has_utf8_locale, terminal_locale,
};

fn environment<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
    move |name| {
        vars.iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.to_string())
    }
}

#[test]
fn a_missing_or_non_utf8_locale_becomes_c_utf8() {
    let default = vec![(LocaleVar::Lang, DEFAULT_LOCALE.to_string())];
    for vars in [
        &[][..],
        &[("LANG", "")],
        &[("LANG", "POSIX")],
        &[("LANG", "de_DE.ISO-8859-1")],
        &[("LC_ALL", "C"), ("LANG", "en_US.UTF-8")],
    ] {
        assert_eq!(terminal_locale(environment(vars)), default, "{vars:?}");
    }
}

#[test]
fn a_utf8_locale_is_kept_as_it_is() {
    assert_eq!(
        terminal_locale(environment(&[("LANG", "en_US.UTF-8")])),
        vec![(LocaleVar::Lang, "en_US.UTF-8".to_string())]
    );
    assert!(has_utf8_locale(environment(&[("LC_CTYPE", "de_DE.utf8@euro")])));
    assert!(has_utf8_locale(environment(&[("LC_ALL", ""), ("LANG", "C.UTF-8")])));
}

/// Runs the command sshd would be given, in a session that starts with only `vars`.
fn session_lang(vars: &[(&str, &str)]) -> String {
    let command = default_lang_command(TerminalProgram::Command("printenv LANG"));
    let output = std::process::Command::new("/bin/sh")
        .args(["-c", &command])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .envs(vars.iter().copied())
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

#[test]
fn the_fallback_command_defaults_lang_only_when_the_session_has_none() {
    assert_eq!(session_lang(&[]), DEFAULT_LOCALE);
    assert_eq!(session_lang(&[("LANG", "en_US.UTF-8")]), "en_US.UTF-8");
}

async fn exec_create_body(env: &[&str]) -> String {
    let directory = tempfile::tempdir().unwrap();
    let fake = FakeExec {
        env: env.iter().map(|pair| pair.to_string()).collect(),
        ..Default::default()
    };
    let socket = fake.serve(directory.path());
    DockerCli::new_local()
        .containers()
        .socket_stream("web")
        .socket_path(socket.to_str().unwrap())
        .default_utf8_locale()
        .connect()
        .await
        .unwrap();
    fake.body("POST /v1.45/containers/web/exec ")
}

#[tokio::test]
async fn a_container_without_a_utf8_locale_gets_one() {
    let body = exec_create_body(&["PATH=/bin"]).await;
    assert!(body.contains(r#""Env":["LANG=C.UTF-8"]"#), "{body}");
}

#[tokio::test]
async fn a_container_with_a_utf8_locale_keeps_it() {
    let body = exec_create_body(&["LANG=en_US.UTF-8"]).await;
    assert!(body.contains(r#""Env":[]"#), "{body}");
}
