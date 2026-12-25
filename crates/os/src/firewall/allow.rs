use crate::escape_arg;
use crate::exec::script::IntoCommand;
use crate::exec::{CommandExecutor, ExecOutput, ExecResult};
use crate::firewall::NetworkProtocol;

pub struct FirewallAllowBuilder<'a> {
    executor: &'a CommandExecutor,
    port: String,
    proto: Option<NetworkProtocol>,
    from_ip: Option<String>,
}

impl<'a> FirewallAllowBuilder<'a> {
    pub fn new(executor: &'a CommandExecutor, port: impl IntoCommand) -> Self {
        Self {
            executor,
            port: port.build_str(),
            proto: None,
            from_ip: None,
        }
    }
    pub fn protocol(mut self, protocol: NetworkProtocol) -> Self {
        self.proto = Some(protocol);
        self
    }
    pub fn from_ip(mut self, ip: impl Into<String>) -> Self {
        self.from_ip = Some(ip.into());
        self
    }

    pub async fn run(self) -> ExecResult<ExecOutput> {
        self.executor.run("ufw", &self.args()).await
    }

    /// ufw takes `port/proto` alone, but `proto P ... port N` once a source is named.
    fn args(&self) -> Vec<String> {
        let mut args = vec!["allow".to_string()];
        match &self.from_ip {
            Some(ip) => {
                if let Some(protocol) = self.proto {
                    args.extend(["proto".to_string(), protocol.as_str().to_string()]);
                }
                args.extend(["from".into(), ip.clone(), "to".into(), "any".into(), "port".into()]);
                args.push(self.port.clone());
            }
            None => args.push(match self.proto {
                Some(protocol) => format!("{}/{}", self.port, protocol.as_str()),
                None => self.port.clone(),
            }),
        }
        args
    }
}

impl<'a> IntoCommand for FirewallAllowBuilder<'a> {
    fn build_str(&self) -> String {
        std::iter::once("ufw".to_string())
            .chain(self.args().iter().map(escape_arg))
            .collect::<Vec<_>>()
            .join(" ")
    }
}
