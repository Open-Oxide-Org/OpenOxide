use app::services::swarm::errors::SwarmError;
use app::services::swarm::friendly_error;
use app::services::swarm::move_data::MoveStep;
use os::exec::ExecError;

fn failed(stderr: &str) -> ExecError {
    ExecError::CommandFailed {
        code: Some(1),
        stderr: stderr.to_string(),
    }
}

#[test]
fn a_swarm_error_reads_as_the_message_the_user_is_shown() {
    let known = failed("  node is not down  ");
    assert_eq!(SwarmError::from(&known).to_string(), friendly_error("node is not down"));
    assert_eq!(
        SwarmError::from(&failed("something else\n")).to_string(),
        "something else"
    );

    let refused = failed("docker swarm ca is not allow-listed");
    assert_eq!(
        SwarmError::for_server(&refused, "m1").to_string(),
        "Update the agent on m1. It is too old to run this Swarm command."
    );
}

#[test]
fn move_steps_keep_their_names() {
    let names = [
        MoveStep::Preflight,
        MoveStep::Stop,
        MoveStep::Copy,
        MoveStep::Verify,
        MoveStep::Repin,
    ]
    .map(|step| step.to_string());
    assert_eq!(names, ["pre-flight check", "stop", "copy", "verify", "repin"]);
}
