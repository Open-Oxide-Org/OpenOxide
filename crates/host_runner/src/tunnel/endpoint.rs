//! Where a host dials the panel: a bare `host:port` is the TCP tunnel listener, a URL is the
//! WebSocket route on the panel's web port.

use agent_grpc::ws::AGENT_TUNNEL_PATH;
use std::fmt;
use std::str::FromStr;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PanelEndpoint {
    Tcp(String),
    WebSocket(WsUrl),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WsUrl {
    secure: bool,
    /// Without brackets.
    host: String,
    port: u16,
    path: String,
}

#[derive(Clone, Copy)]
enum Scheme {
    Ws,
    Wss,
}

impl Scheme {
    fn parse(scheme: &str) -> Option<Self> {
        [Self::Ws, Self::Wss]
            .into_iter()
            .find(|known| scheme.eq_ignore_ascii_case(known.name()))
    }

    fn name(self) -> &'static str {
        match self {
            Self::Ws => "ws",
            Self::Wss => "wss",
        }
    }

    fn default_port(self) -> u16 {
        match self {
            Self::Ws => 80,
            Self::Wss => 443,
        }
    }
}

impl WsUrl {
    pub fn is_secure(&self) -> bool {
        self.secure
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    /// `host:port` to open the TCP connection to.
    pub fn address(&self) -> String {
        match self.host.contains(':') {
            true => format!("[{}]:{}", self.host, self.port),
            false => format!("{}:{}", self.host, self.port),
        }
    }

    fn scheme(&self) -> Scheme {
        if self.secure { Scheme::Wss } else { Scheme::Ws }
    }
}

impl fmt::Display for WsUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}://{}{}", self.scheme().name(), self.address(), self.path)
    }
}

impl fmt::Display for PanelEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tcp(address) => f.write_str(address),
            Self::WebSocket(url) => url.fmt(f),
        }
    }
}

impl FromStr for PanelEndpoint {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let value = value.trim();
        let Some((scheme, rest)) = value.split_once("://") else {
            return match value.rsplit_once(':') {
                Some((host, port)) if !host.is_empty() && port.parse::<u16>().is_ok() && !value.contains('/') => {
                    Ok(Self::Tcp(value.to_string()))
                }
                _ => Err(format!("tunnel address '{value}' is not host:port or a wss:// URL")),
            };
        };
        let scheme = Scheme::parse(scheme).ok_or_else(|| format!("tunnel URL '{value}' must use wss://"))?;
        let (authority, path) = match rest.find('/') {
            Some(slash) => rest.split_at(slash),
            None => (rest, ""),
        };
        let invalid = || format!("tunnel URL '{value}' has no valid host");
        let (host, port) = match authority.strip_prefix('[') {
            Some(bracketed) => {
                let (host, after) = bracketed.split_once(']').ok_or_else(invalid)?;
                (host, after.strip_prefix(':'))
            }
            None => match authority.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (authority, None),
            },
        };
        if host.is_empty() || authority.contains('@') {
            return Err(invalid());
        }
        let port = match port {
            Some(port) => port.parse().map_err(|_| invalid())?,
            None => scheme.default_port(),
        };
        let secure = matches!(scheme, Scheme::Wss);
        let loopback = host == "localhost" || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback());
        if !secure && !loopback {
            return Err(format!("tunnel URL '{value}' must use wss:// (ws:// is loopback only)"));
        }
        Ok(Self::WebSocket(WsUrl {
            secure,
            host: host.to_string(),
            port,
            path: match path {
                "" | "/" => AGENT_TUNNEL_PATH.to_string(),
                path => path.to_string(),
            },
        }))
    }
}
