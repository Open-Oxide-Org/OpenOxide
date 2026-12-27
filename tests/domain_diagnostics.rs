use std::net::Ipv4Addr;
use std::sync::Arc;

use app::models::CertificateType;
use app::services::domains::diagnostics::{
    Certificate, CheckStatus, SslState, acme_email_check, certificate_check, inspect_certificate, local_host, probe,
    proxy_check, public_host_check, request_status, ssl_state, upstream_check, www_port_check, www_twin,
};
use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair, date_time_ymd};
use rustls::RootCertStore;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, UnixTime};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

#[test]
fn local_names_and_bare_addresses_cannot_get_a_public_certificate() {
    for host in [
        "app.localhost",
        "localhost",
        "192.168.1.4",
        "8.8.8.8",
        "nas.local",
        "intranet",
    ] {
        assert!(local_host(host), "{host}");
        assert_eq!(public_host_check(host).status, CheckStatus::Failed);
    }
    assert!(!local_host("app.example.com"));
}

#[test]
fn a_missing_acme_email_fails() {
    assert_eq!(acme_email_check(None).status, CheckStatus::Failed);
    assert_eq!(acme_email_check(Some("  ")).status, CheckStatus::Failed);
    assert_eq!(acme_email_check(Some("ops@example.com")).status, CheckStatus::Ok);
}

#[test]
fn a_stopped_proxy_fails_and_an_unreachable_server_only_warns() {
    let stopped = proxy_check(Ok("stopped"));
    assert_eq!(stopped.status, CheckStatus::Failed);
    assert!(stopped.message.contains("not running"));
    assert_eq!(proxy_check(Ok("not_installed")).status, CheckStatus::Failed);
    assert_eq!(proxy_check(Ok("running")).status, CheckStatus::Ok);
    assert_eq!(proxy_check(Err("ssh failed")).status, CheckStatus::Warning);
}

struct Signed {
    chain: Vec<CertificateDer<'static>>,
    roots: Arc<RootCertStore>,
}

/// A leaf for `app.example.com` signed by a throwaway CA, valid until the given year.
fn signed_until(year: i32) -> Signed {
    let ca_key = KeyPair::generate().unwrap();
    let mut ca = CertificateParams::default();
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca.distinguished_name.push(DnType::OrganizationName, "Test Authority");
    let ca_cert = ca.self_signed(&ca_key).unwrap();
    let issuer = Issuer::new(ca, ca_key);

    let mut leaf = CertificateParams::new(vec!["app.example.com".to_string()]).unwrap();
    leaf.not_before = date_time_ymd(2020, 1, 1);
    leaf.not_after = date_time_ymd(year, 1, 1);
    let leaf = leaf.signed_by(&KeyPair::generate().unwrap(), &issuer).unwrap();

    let mut roots = RootCertStore::empty();
    roots.add(ca_cert.der().clone()).unwrap();
    Signed {
        chain: vec![leaf.der().clone()],
        roots: Arc::new(roots),
    }
}

#[test]
fn a_trusted_certificate_reports_its_issuer_and_expiry() {
    let signed = signed_until(2090);
    let certificate = inspect_certificate(&signed.chain, "app.example.com", signed.roots, UnixTime::now()).unwrap();
    let Certificate::Trusted {
        ref issuer,
        ref expires_on,
        ..
    } = certificate
    else {
        panic!("expected a trusted certificate, got {certificate:?}");
    };
    assert_eq!(issuer, "Test Authority");
    assert_eq!(expires_on, "2090-01-01");
    assert_eq!(
        certificate_check(&certificate, "app.example.com", "").status,
        CheckStatus::Ok
    );
}

#[test]
fn wrong_host_expired_and_unknown_authority_are_told_apart() {
    let signed = signed_until(2090);
    let wrong = inspect_certificate(
        &signed.chain,
        "other.example.com",
        signed.roots.clone(),
        UnixTime::now(),
    );
    assert!(matches!(wrong, Ok(Certificate::WrongHost { .. })), "{wrong:?}");

    let stranger = signed_until(2090).roots;
    let untrusted = inspect_certificate(&signed.chain, "app.example.com", stranger, UnixTime::now());
    assert!(matches!(untrusted, Ok(Certificate::Untrusted { .. })), "{untrusted:?}");

    let old = signed_until(2021);
    let expired = inspect_certificate(&old.chain, "app.example.com", old.roots, UnixTime::now());
    assert!(matches!(expired, Ok(Certificate::Expired { .. })), "{expired:?}");
}

#[tokio::test]
#[expect(deprecated, reason = "the app links ring")]
async fn the_probe_detects_the_traefik_default_certificate() {
    let key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::new(vec!["default.traefik".to_string()]).unwrap();
    params
        .distinguished_name
        .push(DnType::CommonName, "TRAEFIK DEFAULT CERT");
    let certificate = params.self_signed(&key).unwrap();

    let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![certificate.der().clone()],
            PrivateKeyDer::try_from(key.serialize_der()).unwrap(),
        )
        .unwrap();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let _session = TlsAcceptor::from(Arc::new(config)).accept(stream).await;
    });

    let found = probe(address, "app.example.com").await.unwrap();
    assert_eq!(found, Certificate::TraefikDefault);
    let check = certificate_check(&found, "app.example.com", "Start the proxy.");
    assert_eq!(check.status, CheckStatus::Failed);
    assert!(check.message.contains("TRAEFIK DEFAULT CERT"));
}

#[test]
fn www_and_apex_pair_up_and_only_differing_ports_warn() {
    assert_eq!(www_twin("WWW.example.com"), "example.com");
    assert_eq!(www_twin("example.com"), "www.example.com");
    assert!(www_port_check("www.example.com", 5000, "example.com", 5000).is_none());
    let check = www_port_check("www.example.com", 3001, "example.com", 5000).unwrap();
    assert_eq!(check.status, CheckStatus::Warning);
    assert!(check.message.contains("3001") && check.message.contains("5000"));
}

#[tokio::test]
async fn a_bad_gateway_fails_and_an_app_response_passes() {
    for (response, expected) in [
        ("HTTP/1.1 502 Bad Gateway", CheckStatus::Failed),
        ("HTTP/1.1 404 Not Found", CheckStatus::Ok),
    ] {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0; 512];
            let _read = stream.read(&mut request).await.unwrap();
            stream
                .write_all(format!("{response}\r\n\r\n").as_bytes())
                .await
                .unwrap();
        });

        let answer = request_status(address, "app.example.com", "/", false).await;
        assert_eq!(upstream_check(answer, 3001).status, expected, "{response}");
    }
}

#[test]
fn a_missing_certificate_is_pending_only_right_after_saving() {
    let default = Ok(Certificate::TraefikDefault);
    let state = |fresh| ssl_state(&default, CertificateType::LetsEncrypt, fresh).0;
    assert_eq!(state(true), SslState::Pending);
    assert_eq!(state(false), SslState::Error);

    let unreachable = Err("Port 443 timed out.".to_string());
    assert_eq!(
        ssl_state(&unreachable, CertificateType::LetsEncrypt, false).0,
        SslState::Unknown
    );
}
