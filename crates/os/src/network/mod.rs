use crate::exec::CommandExecutor;
use crate::exec::script::IntoCommand;

pub mod command;
pub mod link;
pub mod listening;
pub mod port_probe;
pub mod route;

pub use command::NetworkCommandBuilder;
pub use link::LinkBuilder;
pub use port_probe::{PortProbe, probe_port};
pub use route::{NetworkRoute, parse_addresses, parse_route_table};

pub struct NetworkCli<'a> {
    pub(crate) executor: &'a CommandExecutor,
}

impl<'a> NetworkCli<'a> {
    pub fn interfaces(&self) -> NetworkCommandBuilder<'a> {
        NetworkCommandBuilder::new(
            self.executor,
            "ip",
            vec!["-o".to_string(), "link".to_string(), "show".to_string()],
        )
    }
    pub fn ipv4_addresses(&self) -> NetworkCommandBuilder<'a> {
        NetworkCommandBuilder::new(
            self.executor,
            "ip",
            vec!["-4".into(), "-o".into(), "addr".into(), "show".into()],
        )
    }
    pub fn ip(&self, interface: impl IntoCommand) -> NetworkCommandBuilder<'a> {
        NetworkCommandBuilder::new(
            self.executor,
            "ip",
            vec![
                "-o".to_string(),
                "-4".to_string(),
                "addr".to_string(),
                "show".to_string(),
                "dev".to_string(),
                interface.build_str(),
            ],
        )
    }
    pub fn mac(&self, interface: impl IntoCommand) -> NetworkCommandBuilder<'a> {
        NetworkCommandBuilder::new(
            self.executor,
            "cat",
            vec![format!("/sys/class/net/{}/address", interface.build_str())],
        )
    }
    pub fn ping(&self, host: impl IntoCommand) -> NetworkCommandBuilder<'a> {
        NetworkCommandBuilder::new(
            self.executor,
            "ping",
            vec!["-c".to_string(), "4".to_string(), host.build_str()],
        )
    }
    pub fn download(&self, url: impl IntoCommand, dest: impl IntoCommand) -> NetworkCommandBuilder<'a> {
        NetworkCommandBuilder::new(
            self.executor,
            "curl",
            vec!["-sL".to_string(), url.build_str(), "-o".to_string(), dest.build_str()],
        )
    }
    pub fn upload(&self, file: impl IntoCommand, url: impl IntoCommand) -> NetworkCommandBuilder<'a> {
        NetworkCommandBuilder::new(
            self.executor,
            "curl",
            vec!["-F".to_string(), format!("file=@{}", file.build_str()), url.build_str()],
        )
    }
    pub fn port_open(&self, host: impl IntoCommand, port: impl IntoCommand) -> NetworkCommandBuilder<'a> {
        NetworkCommandBuilder::new(
            self.executor,
            "nc",
            vec![
                "-z".to_string(),
                "-w".to_string(),
                "3".to_string(),
                host.build_str(),
                port.build_str(),
            ],
        )
    }
    pub fn listen_ports(&self) -> NetworkCommandBuilder<'a> {
        NetworkCommandBuilder::new(self.executor, "ss", vec!["-tuln".to_string()])
    }
    pub fn listen_ports_detailed(&self) -> NetworkCommandBuilder<'a> {
        NetworkCommandBuilder::new(self.executor, "ss", vec!["-H".into(), "-ltnu".into()])
    }
    /// [`listen_ports_detailed`](Self::listen_ports_detailed) with the processes holding each socket.
    /// `ss` names another user's process only to root.
    pub fn listen_ports_with_process(&self) -> NetworkCommandBuilder<'a> {
        NetworkCommandBuilder::new(self.executor, "ss", vec!["-H".into(), "-ltnup".into()])
    }
    /// `pid user` lines for these processes.
    pub fn process_users(&self, pids: &[u32]) -> NetworkCommandBuilder<'a> {
        let pids = pids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
        NetworkCommandBuilder::new(
            self.executor,
            "ps",
            vec![
                "-o".into(),
                "pid=".into(),
                "-o".into(),
                "user:32=".into(),
                "-p".into(),
                pids,
            ],
        )
    }
    /// Every address of every interface, both families.
    pub fn addresses(&self) -> NetworkCommandBuilder<'a> {
        NetworkCommandBuilder::new(self.executor, "ip", vec!["-o".into(), "addr".into(), "show".into()])
    }
    /// Established TCP connections to a local port, as `Recv-Q Send-Q Local Peer`.
    pub fn established_tcp(&self, port: u16) -> NetworkCommandBuilder<'a> {
        NetworkCommandBuilder::new(
            self.executor,
            "ss",
            vec![
                "-H".into(),
                "-tn".into(),
                "state".into(),
                "established".into(),
                format!("( sport = :{port} )"),
            ],
        )
    }
    pub fn link(&self, name: impl IntoCommand) -> LinkBuilder<'a> {
        LinkBuilder::new(self.executor, name.build_str())
    }
    pub fn route_table(&self) -> NetworkCommandBuilder<'a> {
        NetworkCommandBuilder::new(self.executor, "ip", vec!["route".to_string(), "show".to_string()])
    }
    pub fn dns_lookup(&self, host: impl IntoCommand) -> NetworkCommandBuilder<'a> {
        NetworkCommandBuilder::new(self.executor, "dig", vec!["+short".to_string(), host.build_str()])
    }
    pub fn public_ip(&self) -> NetworkCommandBuilder<'a> {
        NetworkCommandBuilder::new(
            self.executor,
            "curl",
            vec!["-s".to_string(), "https://ifconfig.me".to_string()],
        )
    }
    pub fn interface_up(&self, name: impl IntoCommand) -> NetworkCommandBuilder<'a> {
        NetworkCommandBuilder::new(
            self.executor,
            "ip",
            vec![
                "link".to_string(),
                "set".to_string(),
                "dev".to_string(),
                name.build_str(),
                "up".to_string(),
            ],
        )
    }
    pub fn interface_down(&self, name: impl IntoCommand) -> NetworkCommandBuilder<'a> {
        NetworkCommandBuilder::new(
            self.executor,
            "ip",
            vec![
                "link".to_string(),
                "set".to_string(),
                "dev".to_string(),
                name.build_str(),
                "down".to_string(),
            ],
        )
    }
}
