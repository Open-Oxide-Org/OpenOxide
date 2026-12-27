use std::{collections::BTreeMap, net::IpAddr};

use crate::exec::{CommandExecutor, ExecResult};

use super::DigResponse;
use crate::dns::types::{
    DigAddressFamily, DigEdnsBufferSize, DigEdnsVersion, DigPort, DigQueryClass, DigRecordType, DigSection, DigTimeout,
    DigTransport, DigTries, DnsName,
};

enum DigTarget {
    Name(DnsName),
    Reverse(IpAddr),
}

/// Every option of one `dig` run; callers fill it through [`DigBuilder`].
#[derive(bon::Builder)]
#[builder(
    builder_type(name = DigBuilder, vis = "pub"),
    start_fn(name = builder, vis = ""),
    finish_fn(name = build, vis = "")
)]
struct DigQuery<'a> {
    #[builder(start_fn)]
    executor: &'a CommandExecutor,
    #[builder(start_fn)]
    target: DigTarget,
    #[builder(field)]
    sections: BTreeMap<DigSection, bool>,
    server: Option<IpAddr>,
    #[builder(default)]
    port: DigPort,
    #[builder(default)]
    record_type: DigRecordType,
    #[builder(default)]
    query_class: DigQueryClass,
    #[builder(default)]
    transport: DigTransport,
    #[builder(default, name = address_family)]
    family: DigAddressFamily,
    #[builder(default)]
    dnssec: bool,
    #[builder(default = true)]
    recurse: bool,
    #[builder(default)]
    trace: bool,
    #[builder(default)]
    short: bool,
    #[builder(default)]
    search: bool,
    #[builder(default)]
    show_search: bool,
    #[builder(default)]
    fail_on_servfail: bool,
    #[builder(default)]
    ignore_truncation: bool,
    #[builder(default)]
    multiline: bool,
    #[builder(default)]
    identify: bool,
    #[builder(default = true)]
    show_command: bool,
    #[builder(default = true)]
    ttl: bool,
    #[builder(default)]
    ttl_units: bool,
    cookie: Option<bool>,
    #[builder(default)]
    nsid: bool,
    edns_version: Option<DigEdnsVersion>,
    edns_buffer_size: Option<DigEdnsBufferSize>,
    #[builder(default)]
    timeout: DigTimeout,
    #[builder(default)]
    tries: DigTries,
}

impl<'a> DigBuilder<'a> {
    pub(crate) fn new(executor: &'a CommandExecutor, name: DnsName) -> Self {
        DigQuery::builder(executor, DigTarget::Name(name))
    }

    pub(crate) fn reverse(executor: &'a CommandExecutor, address: IpAddr) -> Self {
        DigQuery::builder(executor, DigTarget::Reverse(address))
    }
}

impl<S: dig_builder::State> DigBuilder<'_, S> {
    pub fn section(mut self, section: DigSection, enabled: bool) -> Self {
        self.sections.insert(section, enabled);
        self
    }
    pub fn include(self, section: DigSection) -> Self {
        self.section(section, true)
    }
    pub fn exclude(self, section: DigSection) -> Self {
        self.section(section, false)
    }
}

impl<S: dig_builder::IsComplete> DigBuilder<'_, S> {
    pub async fn execute(self) -> ExecResult<DigResponse> {
        self.build().execute().await
    }
}

impl DigQuery<'_> {
    async fn execute(self) -> ExecResult<DigResponse> {
        let output = self.executor.run("dig", self.arguments()).await?;
        Ok(DigResponse::parse(output.stdout))
    }

    fn arguments(&self) -> Vec<String> {
        let mut args = Vec::new();
        if let Some(server) = self.server {
            args.push(format!("@{server}"));
        }
        args.push(format!("-p{}", self.port.get()));
        args.push(format!("+time={}", self.timeout.get()));
        args.push(format!("+tries={}", self.tries.get()));
        toggle(&mut args, "recurse", self.recurse);
        if self.transport == DigTransport::Tcp {
            args.push("+tcp".into());
        }
        match self.family {
            DigAddressFamily::Any => {}
            DigAddressFamily::Ipv4 => args.push("-4".into()),
            DigAddressFamily::Ipv6 => args.push("-6".into()),
        }
        enabled(&mut args, "dnssec", self.dnssec);
        enabled(&mut args, "trace", self.trace);
        enabled(&mut args, "short", self.short);
        enabled(&mut args, "search", self.search);
        enabled(&mut args, "showsearch", self.show_search);
        enabled(&mut args, "fail", self.fail_on_servfail);
        enabled(&mut args, "ignore", self.ignore_truncation);
        enabled(&mut args, "multiline", self.multiline);
        enabled(&mut args, "identify", self.identify);
        toggle(&mut args, "cmd", self.show_command);
        toggle(&mut args, "ttlid", self.ttl);
        enabled(&mut args, "ttlunits", self.ttl_units);
        if let Some(cookie) = self.cookie {
            toggle(&mut args, "cookie", cookie);
        }
        enabled(&mut args, "nsid", self.nsid);
        if let Some(version) = self.edns_version {
            args.push(format!("+edns={}", version.get()));
        }
        if let Some(size) = self.edns_buffer_size {
            args.push(format!("+bufsize={}", size.get()));
        }
        for (section, value) in &self.sections {
            toggle(&mut args, section.as_str(), *value);
        }
        match &self.target {
            DigTarget::Reverse(address) => args.extend(["-x".into(), address.to_string()]),
            DigTarget::Name(name) => args.extend([
                name.as_str().into(),
                self.record_type.as_str().into(),
                self.query_class.as_str().into(),
            ]),
        }
        args
    }
}

fn enabled(args: &mut Vec<String>, option: &str, value: bool) {
    if value {
        args.push(format!("+{option}"));
    }
}
fn toggle(args: &mut Vec<String>, option: &str, value: bool) {
    args.push(format!("+{}{option}", if value { "" } else { "no" }));
}

#[cfg(test)]
#[path = "builder_test.rs"]
mod tests;
