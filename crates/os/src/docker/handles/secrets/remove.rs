use crate::docker::macros::docker_cmd;

docker_cmd! {
    pub struct SecretRemoveBuilder(name) = ["secret", "rm"], api, [run] {}
}
