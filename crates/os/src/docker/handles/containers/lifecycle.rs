use crate::docker::{
    core::{Cpu, Memory},
    handles::containers::query::RestartPolicy,
    macros::docker_cmd,
};

docker_cmd! {
    pub struct ContainerStartBuilder(id) = ["container", "start"], api, [run, into_command] {}
}
docker_cmd! {
    pub struct ContainerStopBuilder(id) = ["container", "stop"], api, [run, argv, into_command] {}
}
docker_cmd! {
    pub struct ContainerRestartBuilder(id) = ["container", "restart"], api, [run, argv, into_command] {}
}
docker_cmd! {
    pub struct ContainerPauseBuilder(id) = ["container", "pause"], api, [run] {}
}
docker_cmd! {
    pub struct ContainerUnpauseBuilder(id) = ["container", "unpause"], api, [run] {}
}
docker_cmd! {
    pub struct ContainerKillBuilder(id) = ["container", "kill"], api, [run] {}
}
docker_cmd! {
    pub struct ContainerWaitBuilder(id) = ["container", "wait"], api, [run] {}
}
docker_cmd! {
    pub struct ContainerPortBuilder(id) = ["container", "port"], api, [run] {}
}
docker_cmd! {
    pub struct ContainerTopBuilder(id) = ["container", "top"], api, [run] {}
}
docker_cmd! {
    pub struct ContainerRmBuilder(id) = ["container", "rm"], api, [run, into_command] {
        flag force = "--force";
        flag volumes = "--volumes";
        flag link = "--link";
    }
}
pub type ContainerRemoveBuilder<'a> = ContainerRmBuilder<'a>;
docker_cmd! {
    pub struct ContainerRenameBuilder(id, name) = ["container", "rename"], api, [run] {}
}
docker_cmd! {
    pub struct ContainerUpdateBuilder(id) = ["container", "update"], api, [run] {
        display memory(Memory) = "--memory";
        text memory_str = "--memory";
        display cpus(Cpu) = "--cpus";
        text cpus_str = "--cpus";
        display restart(RestartPolicy) = "--restart";
    }
}
