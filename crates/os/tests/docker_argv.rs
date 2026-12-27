//! Golden record of the exact arguments every handle builder sends, taken with `echo` as `docker`.

use oxos::docker::core::{Cpu, Memory, Platform, Port, Protocol, types::*};
use oxos::docker::handles::containers::RestartPolicy;
use oxos::docker::handles::services::*;
use oxos::docker::query::filter::*;
use oxos::docker::*;
use oxos::exec::script::IntoCommand;
use tokio::sync::mpsc;

#[derive(Default)]
struct Record(String);

impl Record {
    fn line(&mut self, name: &str, value: impl std::fmt::Display) {
        self.0.push_str(&format!("{name}: {}\n", value.to_string().trim_end()));
    }
    fn ran(&mut self, name: &str, result: DockerResult<DockerOutput>) {
        self.line(name, result.map_or_else(|error| error.to_string(), |out| out.stdout));
    }
    /// `echo` output is not JSON, so a listing fails and quotes the arguments back.
    fn listed<T>(&mut self, name: &str, result: DockerResult<T>) {
        self.line(name, result.err().map(|error| error.to_string()).unwrap_or_default());
    }
}

macro_rules! streamed {
    ($record:ident, $name:literal, |$tx:ident| $call:expr) => {{
        let ($tx, mut rx) = mpsc::channel(16);
        let status = $call.await;
        assert!(status.is_ok(), "{}", $name);
        let mut out = String::new();
        while let Some(event) = rx.recv().await {
            out.push_str(&format!("{event:?};"));
        }
        $record.line($name, out);
    }};
}

async fn containers(d: &DockerCli, r: &mut Record) {
    let c = d.containers();
    r.ran("start", c.start("a").run().await);
    r.line("start.sh", c.start("a").build_str());
    r.ran("stop", c.stop("a").run().await);
    r.line("stop.sh", c.stop("a").build_str());
    r.line("stop.argv", format!("{:?}", c.stop("a").argv()));
    r.ran("restart", c.restart("a").run().await);
    r.line("restart.sh", c.restart("a").build_str());
    r.line("restart.argv", format!("{:?}", c.restart("a").argv()));
    r.ran("pause", c.pause("a").run().await);
    r.ran("unpause", c.unpause("a").run().await);
    r.ran("kill", c.kill("a").run().await);
    r.ran("wait", c.wait("a").run().await);
    r.ran("port", c.port("a").run().await);
    r.ran("top", c.top("a").run().await);
    r.ran("rm", c.rm("a").force().volumes().link().run().await);
    r.line("rm.sh", c.rm("a b").force().build_str());
    r.ran("rename", c.rename("a", "b").run().await);
    let update = c
        .update("a")
        .memory(Memory::mb(1))
        .memory_str("2m")
        .cpus(Cpu::cores(1.5))
        .cpus_str("2")
        .restart(RestartPolicy::Always);
    r.ran("update", update.run().await);
    r.ran(
        "inspect",
        c.inspect_cmd("a").format("{{.Id}}").containers(["b"]).run().await,
    );
    r.line("inspect.sh", c.inspect_cmd("a").containers(["b"]).build_str());

    let create = c
        .create("img")
        .name("n")
        .hostname("h")
        .workdir("/w")
        .user("u")
        .network("net")
        .env("K", "V")
        .envs([("A", "B")])
        .label("l", "1")
        .labels([("m", "2")])
        .publish(Port::tcp(1, 2))
        .sysctl("s", "1")
        .memory(Memory::mb(1))
        .cpus(Cpu::cores(1.0))
        .restart(RestartPolicy::No)
        .memory_reservation(Memory::mb(1))
        .stop_timeout(3)
        .log_driver("json-file")
        .health_cmd("true")
        .health_interval(1)
        .health_timeout(2)
        .health_retries(3)
        .platform(Platform::LinuxAmd64)
        .entrypoint(["e", "f"])
        .command(["c", "d"])
        .tty(true)
        .interactive()
        .detach()
        .rm()
        .privileged()
        .cap_add("A")
        .cap_drop("B")
        .add_host("h:1")
        .dns("1.1.1.1")
        .shm_size("1m")
        .security_opt("o")
        .init()
        .device("/dev/x")
        .network_alias("al")
        .pid("host");
    r.line("create.print", create.print_run());
    r.line("create.argv", format!("{:?}", create.argv()));
    r.ran("create.run", create.run().await);

    let exec = c
        .exec("a")
        .user("u")
        .workdir("/w")
        .env("K", "V")
        .tty(true)
        .interactive()
        .detach();
    r.line("exec.print", exec.print(&["ls"]));
    r.ran("exec", exec.run(["ls"]).await);

    let logs = c.logs("a").follow().timestamps().tail(1).since("s").until("u");
    r.line("logs.print", logs.print());
    r.ran("logs", logs.output_streams().await);
    let stats = c.stats("a").no_stream().containers(["b"]);
    r.ran("stats", stats.run().await);
}

async fn images(d: &DockerCli, r: &mut Record) {
    let i = d.images();
    r.ran("push", i.push("i").run().await);
    r.line("push.sh", i.push("i").build_str());
    r.ran("image.rm", i.rm("i").force().run().await);
    r.line("image.rm.sh", i.rm("i").force().build_str());
    r.ran("tag", i.tag("a", "b").run().await);
    r.line("tag.sh", i.tag("a", "b").build_str());
    r.ran("history", i.history("i").run().await);
    r.line("history.sh", i.history("i").build_str());
    r.ran("save", i.save("i").output("o").run().await);
    r.line("save.sh", i.save("i").output("o").build_str());
    r.ran("load", i.load().input("f").run().await);
    r.line("load.sh", i.load().input("f").build_str());
    r.ran("import", i.import("s").message("m").run().await);
    r.line("import.sh", i.import("s").message("m").build_str());

    let pull = i.pull("i").platform(Platform::LinuxArm64).all_tags();
    r.line("pull.print", pull.print());
    r.ran("pull", pull.pull().await);

    let build = i
        .build("ctx")
        .dockerfile("D")
        .tag("t")
        .target("g")
        .build_arg("k", "v")
        .cache_from("cf")
        .cache_to("ct")
        .secret("s")
        .ssh("h")
        .no_cache()
        .pull()
        .platform(Platform::LinuxAmd64)
        .label("l", "1")
        .progress(BuildProgress::Plain);
    r.line("build.print", build.print());
    r.ran("build", build.build().await);

    let list = i.list().all().filter(ImageFilter::reference("r"));
    r.line("image.ls", list.print());
}

async fn resources(d: &DockerCli, r: &mut Record) {
    let n = d.networks();
    r.ran("network.rm", n.rm("n").run().await);
    r.ran("network.connect", n.connect("n", "c").run().await);
    r.line("network.connect.sh", n.connect("n", "c").build_str());
    r.ran("network.disconnect", n.disconnect("n", "c").run().await);
    r.ran("network.inspect", n.inspect_cmd("n").run().await);
    r.line("network.inspect.sh", n.inspect_cmd("n").build_str());
    r.line("network.ls", n.list().filter(NetworkFilter::name("x")).print());
    let create = n
        .create("n")
        .driver(NetworkDriver::Overlay)
        .subnet("s")
        .gateway("g")
        .label("l", "1")
        .opt("o", "2")
        .attachable()
        .internal()
        .ipv6()
        .scope(NetworkScope::Swarm);
    r.line("network.create", create.print());

    let v = d.volumes();
    r.ran("volume.rm", v.rm("v").run().await);
    r.line("volume.ls", v.list().filter(VolumeFilter::name("x")).print());
    let create = v.create("v").driver(VolumeDriver::Local).label("l", "1").opt("o", "2");
    r.line("volume.create", create.print());
}

async fn services(d: &DockerCli, r: &mut Record) {
    let s = d.services();
    let create = || s.create("img").name("n").replicas(2).env("K", "V");
    r.ran("service.create", create().run().await);
    r.line("service.create.sh", create().build_str());
    r.ran("service.rm", s.remove("s").run().await);
    r.line("service.rm.sh", s.remove("s").build_str());
    r.ran("service.inspect", s.inspect_cmd("s").run().await);
    r.line("service.inspect.sh", s.inspect_cmd("s").build_str());
    let list = || {
        s.list()
            .filter(ServiceFilter::id("1"))
            .filters([ServiceFilter::name("x")])
    };
    r.ran("service.ls", list().run().await);
    r.line("service.ls.sh", list().build_str());
    r.listed("service.ls.json", list().run_json().await);
    let ps = || {
        s.ps("s")
            .filter(TaskFilter::Id("1".into()))
            .filters([TaskFilter::Name("x".into())])
            .no_trunc()
    };
    r.ran("service.ps", ps().format("f").run().await);
    r.line("service.ps.sh", ps().build_str());
    r.listed("service.ps.json", ps().run_json().await);
    let logs = || s.logs("s").follow().timestamps().since("s").no_task_ids().tail("1");
    r.ran("service.logs", logs().run().await);
    r.line("service.logs.sh", logs().build_str());
    streamed!(r, "service.logs.stream", |tx| logs().stream(tx));
    r.ran("scale", s.scale().detach().service("a", 1).service("b", 2).run().await);
    r.line("scale.sh", s.scale().service("a", 1).build_str());
    r.ran("rollback", s.rollback("s").detach().run().await);
    r.line("rollback.sh", s.rollback("s").build_str());

    let target = MountTarget::new("/t").unwrap();
    let name = PayloadName::new("p").unwrap();
    let pref = SpreadPreference::node_label("z").unwrap();
    let update = || {
        s.update("s")
            .image("i")
            .replicas(1)
            .force()
            .label_add("a", "1")
            .label_rm("b")
            .env_add("c", "2")
            .env_rm("d")
            .limit_memory("1m")
            .update_parallelism(1)
            .update_delay("1s")
            .update_order(UpdateOrder::StartFirst)
            .update_failure_action(FailureAction::Rollback)
            .rollback_order(UpdateOrder::StopFirst)
            .rollback_parallelism(2)
            .rollback_delay("2s")
            .network_add("n1")
            .network_rm("n2")
            .constraint_add("c1")
            .constraint_rm("c2")
            .publish_add(PublishedPort::new(80, 81).unwrap())
            .publish_rm(82, Protocol::Tcp)
            .mount_add(ServiceMount::tmpfs(target.clone()))
            .mount_rm(&target)
            .config_add(PayloadMount::new(name.clone()))
            .config_rm(&name)
            .secret_add(PayloadMount::new(name.clone()))
            .secret_rm(&name)
            .placement_pref_add(&pref)
            .placement_pref_rm(&pref)
            .limit_cpu("1")
            .reserve_cpu("2")
            .reserve_memory("3m")
            .health_cmd("h")
            .health_interval("1s")
            .health_timeout("2s")
            .health_retries(3)
            .health_start_period("4s")
            .with_registry_auth()
            .detach()
    };
    r.line("update.argv", format!("{:?}", update().argv()));
    r.line("update.sh", update().build_str());
    r.ran("update", update().run().await);
}

async fn cluster(d: &DockerCli, r: &mut Record) {
    let n = d.nodes();
    r.ran("promote", n.promote("n").run().await);
    r.ran("demote", n.demote("n").run().await);
    r.ran("node.rm", n.remove("n").force().run().await);
    r.line("node.rm.print", n.remove("n").force().print());
    r.line("node.rm.sh", n.remove("n").build_str());
    let list = || {
        n.list()
            .filter(NodeFilter::Id("1".into()))
            .filters([NodeFilter::Name("x".into())])
    };
    r.ran("node.ls", list().run().await);
    r.listed("node.ls.json", list().run_json().await);
    let ps = || {
        n.ps("n")
            .filter(TaskFilter::Id("1".into()))
            .filters([TaskFilter::Name("x".into())])
    };
    r.ran("node.ps", ps().run().await);
    r.listed("node.ps.json", ps().run_json().await);
    let update = || {
        n.update("n")
            .availability(NodeAvailability::Drain)
            .role(NodeRole::Manager)
            .label("a", "1")
            .remove_label("b")
    };
    r.line("node.update.print", update().print());
    r.line("node.update.sh", update().build_str());
    r.ran("node.update", update().run().await);

    let w = d.swarm();
    let init = || {
        w.init()
            .advertise_addr("a")
            .listen_addr("l")
            .force_new_cluster()
            .data_path_port(1)
            .default_addr_pool("p")
            .default_addr_pool_mask_length(24)
    };
    r.ran("init", init().run().await);
    r.line("init.sh", init().build_str());
    let join = w
        .join()
        .remote("r:1")
        .token("t")
        .advertise_addr("a")
        .listen_addr("l")
        .data_path_port(1);
    r.ran("join", join.run().await);
    r.ran("leave", w.leave().force().run().await);
    r.line("leave.print", w.leave().force().print());
    r.line("leave.sh", w.leave().build_str());
    let update = w
        .update()
        .autolock(true)
        .task_history_limit(1)
        .cert_expiry("1h")
        .snapshot_interval(2)
        .dispatcher_heartbeat("5s");
    r.ran("swarm.update", update.run().await);
    let ca = w
        .ca()
        .rotate()
        .detach()
        .cert_expiry("1h")
        .external_ca("url=u")
        .ca_cert("c")
        .ca_key("k");
    r.ran("ca", ca.run().await);
    r.ran("active", w.active().run().await);
    r.line("active.sh", w.active().build_str());

    let s = d.stacks();
    r.ran("stack.rm", s.remove("s").run().await);
    r.line("stack.rm.sh", s.remove("s").build_str());
    r.ran("stack.config", s.config().compose_file("f").run().await);
    r.line("stack.config.sh", s.config().compose_file("f").build_str());
    r.ran("stack.ls", s.list().run().await);
    r.line("stack.ls.sh", s.list().build_str());
    r.listed("stack.ls.json", s.list().run_json().await);
    let ps = || {
        s.ps("s")
            .filter(TaskFilter::Id("1".into()))
            .filters([TaskFilter::Name("x".into())])
    };
    r.ran("stack.ps", ps().run().await);
    r.line("stack.ps.sh", ps().build_str());
    r.listed("stack.ps.json", ps().run_json().await);
    r.ran("stack.services", s.services("s").format("f").run().await);
    r.line("stack.services.sh", s.services("s").build_str());
    let deploy = || {
        s.deploy("s")
            .compose_file("f")
            .with_registry_auth()
            .prune()
            .resolve_image(ResolveImage::Never)
            .flags(["--x"])
    };
    r.line("stack.deploy", format!("{:?}", deploy().argv()));

    r.ran("secret.rm", d.secrets().remove("s").run().await);
    r.ran(
        "secret.ls",
        d.secrets().list().filter(SecretFilter::name("x")).run().await,
    );
    let secrets = d.secrets().list().filters([SecretFilter::id("1")]);
    r.listed("secret.ls.json", secrets.run_json().await);
    r.ran(
        "secret.create",
        d.secrets().create("s").label("a", "1").from_string("v").run().await,
    );
    r.ran("config.rm", d.configs().remove("c").run().await);
    r.ran(
        "config.ls",
        d.configs().list().filter(ConfigFilter::name("x")).run().await,
    );
    let configs = d.configs().list().filters([ConfigFilter::id("1")]);
    r.listed("config.ls.json", configs.run_json().await);
    r.ran(
        "config.create",
        d.configs().create("c").label("a", "1").from_string("v").run().await,
    );

    let events = || d.system().events().filter("f").since("s").until("u").format("x");
    streamed!(r, "events", |tx| events().stream(tx));
    r.listed("info", d.system().info().format("f").run().await);
}

async fn compose(d: &DockerCli, r: &mut Record) {
    let c = d.compose();
    macro_rules! scoped {
        ($builder:expr) => {
            $builder.file("f").env_file("e").project("p").profile("q")
        };
    }
    macro_rules! both {
        ($name:literal, $builder:expr) => {{
            r.line(concat!($name, ".sh"), scoped!($builder).build_str());
            r.ran($name, scoped!($builder).run().await);
        }};
    }
    both!(
        "up",
        c.up()
            .service("s")
            .detach()
            .build()
            .pull_always()
            .no_build()
            .no_deps()
            .remove_orphans()
            .force_recreate()
            .no_recreate()
            .no_start()
            .quiet_pull()
            .abort_on_container_exit()
            .wait()
            .timeout(1)
            .scale("s", 2)
    );
    r.line("up.print", c.up().detach().print());
    streamed!(r, "up.stream", |tx| c.up().stream(tx));
    both!("down", c.down().volumes().remove_orphans().rmi(RmiMode::All).timeout(1));
    r.line("down.print", c.down().print());
    both!(
        "compose.build",
        c.build()
            .service("s")
            .no_cache()
            .pull()
            .quiet()
            .build_arg("k", "v")
            .ssh("h")
            .progress(BuildProgress::Plain)
    );
    streamed!(r, "compose.build.stream", |tx| c.build().stream(tx));
    both!("compose.pull", c.pull().service("s").ignore_pull_failures().parallel());
    streamed!(r, "compose.pull.stream", |tx| c.pull().stream(tx));
    both!("compose.push", c.push().service("s").ignore_push_failures());
    streamed!(r, "compose.push.stream", |tx| c.push().stream(tx));
    both!("compose.start", c.start().service("s"));
    both!("compose.stop", c.stop().service("s").timeout(1));
    both!("compose.rm", c.rm().service("s").force().stop().volumes());
    both!("compose.restart", c.restart(["a", "b"]).timeout(1));
    r.line("compose.restart.print", c.restart(["a"]).print());
    both!(
        "compose.config",
        c.config().hash("h").no_interpolate().quiet().services().volumes()
    );
    r.listed("compose.config.json", scoped!(c.config()).run_json().await);
    both!(
        "compose.ps",
        c.ps().all().service("s").filter("f").status("t").quiet().services()
    );
    r.line("compose.ps.print", c.ps().print());
    r.listed("compose.ps.json", scoped!(c.ps()).list().await);

    let exec = || {
        scoped!(
            c.exec("s")
                .detach()
                .env("k", "v")
                .user("u")
                .workdir("/w")
                .privileged()
                .index(1)
        )
    };
    r.line("compose.exec.sh", exec().build_str());
    r.ran("compose.exec", exec().run(["ls"]).await);
    streamed!(r, "compose.exec.stream", |tx| exec().stream(["ls"], tx));
    let run = || {
        scoped!(
            c.run("s")
                .build()
                .detach()
                .entrypoint("e")
                .env("k", "v")
                .publish("1")
                .rm()
                .service_ports()
                .user("u")
                .workdir("/w")
                .volume("v")
        )
    };
    r.line("compose.run.sh", run().build_str());
    r.ran("compose.run", run().run(["ls"]).await);
    streamed!(r, "compose.run.stream", |tx| run().stream(["ls"], tx));

    let logs = || {
        scoped!(
            c.logs("s")
                .project_directory("/d")
                .follow()
                .tail(1)
                .timestamps()
                .no_color()
                .since("s")
                .until("u")
        )
    };
    r.line("compose.logs.sh", logs().build_str());
    r.line("compose.logs.print", logs().print());
    r.ran("compose.logs", logs().output().await);
    let custom = || c.custom(["x", "y"]).file("f").env_file("e").project("p");
    r.line("custom.argv", format!("{:?}", custom().argv()));
    r.ran("custom", custom().run().await);
}

#[tokio::test]
async fn every_builder_sends_the_recorded_arguments() {
    let docker = DockerCli::with_executable("echo");
    let mut record = Record::default();
    containers(&docker, &mut record).await;
    images(&docker, &mut record).await;
    resources(&docker, &mut record).await;
    services(&docker, &mut record).await;
    cluster(&docker, &mut record).await;
    compose(&docker, &mut record).await;
    if std::env::var_os("RECORD_ARGV").is_some() {
        std::fs::write(
            concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/docker_argv.txt"),
            &record.0,
        )
        .unwrap();
    }
    assert_eq!(record.0, include_str!("fixtures/docker_argv.txt"));
}
