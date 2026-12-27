//! Explains why a browser would call an HTTPS domain "Not Secure": the settings, the proxy and the
//! certificate actually being served.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, ring, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use serde::Serialize;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use x509_parser::prelude::{FromDer, X509Certificate};

use crate::models::{CertificateType, Server};
use crate::services::proxy;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
const PROXY_TIMEOUT: Duration = Duration::from_secs(8);
const EXPIRY_WARNING_DAYS: i64 = 14;
const TRAEFIK_DEFAULT_CERT: &str = "TRAEFIK DEFAULT CERT";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckKind {
    PublicHost,
    HttpsEntrypoint,
    AcmeEmail,
    Proxy,
    Cloudflare,
    Ports,
    Certificate,
    WwwPort,
    Upstream,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Ok,
    Warning,
    Failed,
}

#[derive(Debug, Serialize)]
pub struct DomainCheck {
    pub kind: CheckKind,
    pub status: CheckStatus,
    pub message: String,
}

impl DomainCheck {
    fn new(kind: CheckKind, status: CheckStatus, message: impl Into<String>) -> Self {
        Self {
            kind,
            status,
            message: message.into(),
        }
    }
}

/// What the served certificate turned out to be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Certificate {
    TraefikDefault,
    Expired {
        issuer: String,
        expired_on: String,
    },
    WrongHost {
        issuer: String,
    },
    Untrusted {
        issuer: String,
    },
    Trusted {
        issuer: String,
        expires_on: String,
        days_left: i64,
    },
}

/// The domain as the user has it in the form, with what its DNS lookup found.
pub struct Target<'a> {
    pub host: &'a str,
    pub certificate_type: CertificateType,
    /// A custom entrypoint listens on a port only the Traefik config knows, so nothing is probed.
    pub custom_entrypoint: bool,
    pub server: Option<&'a Server>,
    /// The server's public address, where its own certificate and ports are checked.
    pub origin: Option<Ipv4Addr>,
    pub resolved: &'a [IpAddr],
    pub dns_valid: bool,
    pub cloudflare: bool,
}

pub async fn diagnose(target: Target<'_>) -> Vec<DomainCheck> {
    let lets_encrypt = target.certificate_type == CertificateType::LetsEncrypt;
    let local = local_host(target.host);
    let mut checks = Vec::new();

    if lets_encrypt {
        checks.push(public_host_check(target.host));
    }
    if let Some(server) = target.server {
        if !server.proxy_https_enabled {
            checks.push(DomainCheck::new(
                CheckKind::HttpsEntrypoint,
                CheckStatus::Failed,
                "HTTPS is disabled on this server's proxy. Enable it in Traefik settings.",
            ));
        }
        if lets_encrypt {
            checks.push(acme_email_check(server.proxy_acme_email.as_deref()));
        }
        checks.push(server_proxy_check(server).await);
    }
    if target.cloudflare {
        checks.push(cloudflare_check(lets_encrypt));
    }

    let address = probe_address(target.server.is_some(), target.origin, target.resolved);
    match address {
        _ if target.custom_entrypoint => {}
        Some(ip) if !local => {
            let (certificate, http) = tokio::join!(
                probe(SocketAddr::new(ip, 443), target.host),
                connect(SocketAddr::new(ip, 80)),
            );
            checks.push(ports_check(certificate.is_ok(), http.is_ok(), lets_encrypt));
            match certificate {
                Ok(certificate) => {
                    let hint = likely_cause(&target, &checks);
                    let mut check = certificate_check(&certificate, target.host, &hint);
                    // Cloudflare accepts its own origin certificates, which no browser trusts.
                    if target.cloudflare && matches!(certificate, Certificate::Untrusted { .. }) {
                        check.status = CheckStatus::Warning;
                        check
                            .message
                            .push_str(" Behind Cloudflare this is fine for an Origin CA certificate.");
                    }
                    checks.push(check);
                }
                Err(error) => checks.push(DomainCheck::new(CheckKind::Certificate, CheckStatus::Failed, error)),
            }
        }
        _ => checks.push(DomainCheck::new(
            CheckKind::Certificate,
            CheckStatus::Warning,
            "Certificate not probed: there is no public address to check.",
        )),
    }
    checks
}

/// The server's own address, so a CDN in front of the host cannot answer for it. Only public
/// addresses are dialled, so the panel cannot be used to inspect its private network.
pub fn probe_address(has_server: bool, origin: Option<Ipv4Addr>, resolved: &[IpAddr]) -> Option<IpAddr> {
    let candidates: Vec<IpAddr> = if has_server {
        origin.map(IpAddr::V4).into_iter().collect()
    } else {
        resolved.to_vec()
    };
    candidates.into_iter().find(|ip| routable(*ip))
}

pub async fn server_proxy_check(server: &Server) -> DomainCheck {
    let state = match tokio::time::timeout(PROXY_TIMEOUT, proxy::status(server)).await {
        Ok(Ok(report)) => Ok(report.status),
        Ok(Err(error)) => Err(error),
        Err(_) => Err("the server did not answer in time".to_string()),
    };
    proxy_check(state.as_deref().map_err(String::as_str))
}

/// Names and addresses no public certificate authority will issue for.
pub fn local_host(host: &str) -> bool {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    host.parse::<IpAddr>().is_ok()
        || !host.contains('.')
        || [
            ".localhost",
            ".local",
            ".internal",
            ".lan",
            ".home.arpa",
            ".test",
            ".invalid",
        ]
        .iter()
        .any(|suffix| host.ends_with(suffix))
}

fn routable(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => crate::services::server::public_ip::public_ipv4(&ip.to_string()).is_some(),
        IpAddr::V6(ip) => {
            ip.to_ipv4_mapped().is_none()
                && !(ip.is_loopback()
                    || ip.is_unspecified()
                    || ip.is_multicast()
                    || ip.is_unique_local()
                    || ip.is_unicast_link_local())
        }
    }
}

pub fn public_host_check(host: &str) -> DomainCheck {
    if local_host(host) {
        DomainCheck::new(
            CheckKind::PublicHost,
            CheckStatus::Failed,
            "Local domains and bare IPs cannot get a Let's Encrypt certificate. Use a public hostname.",
        )
    } else {
        DomainCheck::new(CheckKind::PublicHost, CheckStatus::Ok, "Public hostname.")
    }
}

pub fn acme_email_check(email: Option<&str>) -> DomainCheck {
    if email.is_none_or(|email| email.trim().is_empty()) {
        DomainCheck::new(
            CheckKind::AcmeEmail,
            CheckStatus::Failed,
            "ACME email missing in Traefik settings, so no certificate is requested.",
        )
    } else {
        DomainCheck::new(CheckKind::AcmeEmail, CheckStatus::Ok, "ACME email is set.")
    }
}

/// `state` is the proxy status the server reported, or why it could not be asked.
pub fn proxy_check(state: Result<&str, &str>) -> DomainCheck {
    let (status, message) = match state {
        Ok("running") => (CheckStatus::Ok, "openoxide-traefik is running.".to_string()),
        Ok("not_installed") => (
            CheckStatus::Failed,
            "openoxide-traefik is not installed on this server. Set up the proxy.".to_string(),
        ),
        Ok(_) => (
            CheckStatus::Failed,
            "openoxide-traefik is not running. Start the proxy on this server.".to_string(),
        ),
        Err(error) => (
            CheckStatus::Warning,
            format!("Could not check openoxide-traefik: {error}"),
        ),
    };
    DomainCheck::new(CheckKind::Proxy, status, message)
}

fn cloudflare_check(lets_encrypt: bool) -> DomainCheck {
    let message = if lets_encrypt {
        "Cloudflare proxy (orange cloud) may block the HTTP-01 challenge. Use DNS only until issued, then Full (strict)."
    } else {
        "Cloudflare proxy is on: browsers see Cloudflare's certificate, not this server's."
    };
    DomainCheck::new(CheckKind::Cloudflare, CheckStatus::Warning, message)
}

fn ports_check(https: bool, http: bool, lets_encrypt: bool) -> DomainCheck {
    let (status, message) = match (https, http) {
        (false, _) => (
            CheckStatus::Failed,
            "Port 443 unreachable. Open ports 80 and 443 in the firewall or security group.",
        ),
        (true, false) if lets_encrypt => (
            CheckStatus::Failed,
            "Port 80 unreachable, so the HTTP-01 challenge fails. Open it in the firewall.",
        ),
        (true, false) => (CheckStatus::Warning, "Port 80 unreachable, so HTTP cannot redirect."),
        (true, true) => (CheckStatus::Ok, "Ports 80 and 443 are reachable."),
    };
    DomainCheck::new(CheckKind::Ports, status, message)
}

/// Why a certificate has probably not been issued, taken from the first thing already found wrong.
fn likely_cause(target: &Target<'_>, checks: &[DomainCheck]) -> String {
    let failed = |kind| {
        checks
            .iter()
            .any(|check| check.kind == kind && check.status == CheckStatus::Failed)
    };
    let cause = if target.certificate_type != CertificateType::LetsEncrypt {
        "Upload a certificate that matches this host."
    } else if !target.dns_valid {
        "DNS mismatch: point the record at this server first."
    } else if failed(CheckKind::AcmeEmail) {
        "Set the ACME email in Traefik settings."
    } else if failed(CheckKind::Proxy) {
        "Start the proxy."
    } else if target.cloudflare {
        "Turn off the Cloudflare proxy until the certificate is issued."
    } else if failed(CheckKind::Ports) {
        "Open port 80 for the HTTP-01 challenge."
    } else {
        "Save the domain, wait a minute, then check the Traefik logs for ACME errors."
    };
    cause.to_string()
}

pub fn certificate_check(certificate: &Certificate, host: &str, hint: &str) -> DomainCheck {
    let (status, message) = match certificate {
        Certificate::TraefikDefault => (
            CheckStatus::Failed,
            format!("Serving the self-signed {TRAEFIK_DEFAULT_CERT}. {hint}"),
        ),
        Certificate::Expired { issuer, expired_on } => (
            CheckStatus::Failed,
            format!("Certificate from {issuer} expired on {expired_on}. {hint}"),
        ),
        Certificate::WrongHost { issuer } => (
            CheckStatus::Failed,
            format!("Certificate from {issuer} does not cover {host}. {hint}"),
        ),
        Certificate::Untrusted { issuer } => (
            CheckStatus::Failed,
            format!("Certificate from {issuer} is not trusted by browsers (self-signed, staging or incomplete chain)."),
        ),
        Certificate::Trusted {
            issuer,
            expires_on,
            days_left,
        } if *days_left < EXPIRY_WARNING_DAYS => (
            CheckStatus::Warning,
            format!("Certificate from {issuer} expires on {expires_on}; renewal may be failing."),
        ),
        Certificate::Trusted { issuer, expires_on, .. } => (
            CheckStatus::Ok,
            format!("Trusted certificate from {issuer}, valid until {expires_on}."),
        ),
    };
    DomainCheck::new(CheckKind::Certificate, status, message)
}

/// Classifies a served chain (leaf first) against `roots`, as a browser would at `now`.
pub fn inspect_certificate(
    chain: &[CertificateDer<'_>],
    host: &str,
    roots: Arc<RootCertStore>,
    now: UnixTime,
) -> Result<Certificate, String> {
    let (leaf, intermediates) = chain.split_first().ok_or("The server sent no certificate.")?;
    let (_, parsed) = X509Certificate::from_der(leaf).map_err(|error| format!("Unreadable certificate: {error}"))?;
    let name = |name: &x509_parser::x509::X509Name<'_>| {
        name.iter_organization()
            .chain(name.iter_common_name())
            .find_map(|attribute| attribute.as_str().ok().map(str::to_string))
    };
    let is_default = parsed
        .subject()
        .iter_common_name()
        .any(|attribute| attribute.as_str().is_ok_and(|cn| cn == TRAEFIK_DEFAULT_CERT));
    if is_default {
        return Ok(Certificate::TraefikDefault);
    }

    let issuer = name(parsed.issuer()).unwrap_or_else(|| "an unknown issuer".to_string());
    let not_after = parsed.validity().not_after;
    let expires_on = not_after.to_datetime().date().to_string();
    let seconds_left = not_after.timestamp() - now.as_secs() as i64;
    if seconds_left < 0 {
        return Ok(Certificate::Expired {
            issuer,
            expired_on: expires_on,
        });
    }

    let server_name = ServerName::try_from(host.to_string()).map_err(|error| error.to_string())?;
    let verifier = WebPkiServerVerifier::builder_with_provider(roots, provider())
        .build()
        .map_err(|error| error.to_string())?;
    Ok(
        match verifier.verify_server_cert(leaf, intermediates, &server_name, &[], now) {
            Ok(_) => Certificate::Trusted {
                issuer,
                expires_on,
                days_left: seconds_left / 86_400,
            },
            Err(rustls::Error::InvalidCertificate(
                CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. },
            )) => Certificate::WrongHost { issuer },
            Err(_) => Certificate::Untrusted { issuer },
        },
    )
}

async fn connect(address: SocketAddr) -> Result<TcpStream, String> {
    tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(address))
        .await
        .map_err(|_| format!("Port {} timed out.", address.port()))?
        .map_err(|error| format!("Port {} unreachable: {error}", address.port()))
}

/// The other half of a `www` pair: `www.example.com` for `example.com`, and the reverse.
pub fn www_twin(host: &str) -> String {
    let host = host.trim().to_ascii_lowercase();
    match host.strip_prefix("www.") {
        Some(apex) => apex.to_string(),
        None => format!("www.{host}"),
    }
}

pub fn www_port_check(host: &str, port: i32, twin: &str, twin_port: i32) -> Option<DomainCheck> {
    (port != twin_port).then(|| {
        DomainCheck::new(
            CheckKind::WwwPort,
            CheckStatus::Warning,
            format!(
                "{host} uses container port {port} but {twin} uses {twin_port}. Use the same port unless they are different apps."
            ),
        )
    })
}

/// The live route still forwards to the saved port, so another one cannot be tested yet.
pub fn unsaved_port_check(port: i32, saved_port: i32) -> DomainCheck {
    DomainCheck::new(
        CheckKind::Upstream,
        CheckStatus::Warning,
        format!("Save to test container port {port}: the live route still uses {saved_port}."),
    )
}

/// Judges what the route answered for a domain forwarding to `port`.
pub fn upstream_check(answer: Result<u16, String>, port: i32) -> DomainCheck {
    let (status, message) = match answer {
        Ok(code @ (502 | 504)) => (
            CheckStatus::Failed,
            format!("Traefik answered {code}: nothing is responding on container port {port}."),
        ),
        Ok(503) => (
            CheckStatus::Warning,
            format!("HTTP 503: no healthy app behind container port {port}, or the app is unavailable."),
        ),
        Ok(code) => (
            CheckStatus::Ok,
            format!("HTTP {code} from the route to container port {port}."),
        ),
        Err(error) => (CheckStatus::Warning, format!("Could not request the route: {error}")),
    };
    DomainCheck::new(CheckKind::Upstream, status, message)
}

/// The status the proxy at `address` answers with for a `GET` of the domain's path.
pub async fn request_status(address: SocketAddr, host: &str, path: &str, tls: bool) -> Result<u16, String> {
    let request = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    tokio::time::timeout(PROXY_TIMEOUT, async {
        if tls {
            read_status(handshake(address, host).await?, &request).await
        } else {
            read_status(connect(address).await?, &request).await
        }
    })
    .await
    .map_err(|_| "The app did not answer in time.".to_string())?
}

async fn read_status(mut stream: impl AsyncRead + AsyncWrite + Unpin, request: &str) -> Result<u16, String> {
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|error| error.to_string())?;
    let mut line = String::new();
    BufReader::new(stream)
        .read_line(&mut line)
        .await
        .map_err(|error| error.to_string())?;
    line.split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| "The server did not send an HTTP response.".to_string())
}

/// How a saved HTTPS domain's certificate reads in the domain list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SslState {
    Issued,
    Pending,
    /// Served, but by an authority browsers do not know, such as a CDN's origin CA.
    Untrusted,
    Error,
    Unknown,
}

/// `fresh` marks a domain saved moments ago, whose Let's Encrypt certificate may still be on its way.
pub fn ssl_state(
    served: &Result<Certificate, String>,
    certificate_type: CertificateType,
    fresh: bool,
) -> (SslState, String) {
    let lets_encrypt = certificate_type == CertificateType::LetsEncrypt;
    match served {
        Ok(Certificate::Trusted { issuer, expires_on, .. }) => (
            SslState::Issued,
            format!("Certificate from {issuer}, valid until {expires_on}."),
        ),
        _ if lets_encrypt && fresh => (
            SslState::Pending,
            "Let's Encrypt is issuing the certificate automatically. Nothing to upload.".to_string(),
        ),
        // An unreachable port says nothing about the certificate.
        Err(error) => (SslState::Unknown, format!("Could not check the certificate. {error}")),
        Ok(Certificate::Untrusted { issuer }) if !lets_encrypt => (
            SslState::Untrusted,
            format!("Certificate from {issuer} is not trusted by browsers on its own."),
        ),
        Ok(certificate) => {
            let hint = if lets_encrypt {
                "Run Validate to check DNS and ports 80 and 443."
            } else {
                "Switch to Let's Encrypt (Automatic), or check your certificate."
            };
            (
                SslState::Error,
                certificate_check(certificate, "this host", hint).message,
            )
        }
    }
}

/// Reads the certificate served for `host` at `address`. Nothing is sent after the handshake.
pub async fn probe(address: SocketAddr, host: &str) -> Result<Certificate, String> {
    let session = handshake(address, host).await?;
    let roots = RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    inspect_certificate(
        session.get_ref().1.peer_certificates().unwrap_or_default(),
        host,
        Arc::new(roots),
        UnixTime::now(),
    )
}

async fn handshake(address: SocketAddr, host: &str) -> Result<TlsStream<TcpStream>, String> {
    let server_name = ServerName::try_from(host.to_string()).map_err(|error| error.to_string())?;
    let config = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(|error| error.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AcceptAny(provider())))
        .with_no_client_auth();
    let stream = connect(address).await?;
    tokio::time::timeout(
        CONNECT_TIMEOUT,
        TlsConnector::from(Arc::new(config)).connect(server_name, stream),
    )
    .await
    .map_err(|_| "TLS handshake timed out.".to_string())?
    .map_err(|error| format!("TLS handshake failed: {error}"))
}

#[expect(deprecated, reason = "the app links ring, as the rest of the codebase does")]
fn provider() -> Arc<CryptoProvider> {
    Arc::new(ring::default_provider())
}

/// Lets the handshake finish with any certificate, so a broken one can be read and judged afterwards.
#[derive(Debug)]
struct AcceptAny(Arc<CryptoProvider>);

impl ServerCertVerifier for AcceptAny {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}
