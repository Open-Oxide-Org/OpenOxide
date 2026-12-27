use crate::docker::macros::docker_cmd;

docker_cmd! {
    pub struct SwarmInitBuilder() = ["swarm", "init"], api, [run, into_command] {
        value advertise_addr = "--advertise-addr";
        value listen_addr = "--listen-addr";
        flag force_new_cluster = "--force-new-cluster";
        display data_path_port(u16) = "--data-path-port";
        value default_addr_pool = "--default-addr-pool";
        display default_addr_pool_mask_length(u8) = "--default-addr-pool-mask-length";
    }
}
