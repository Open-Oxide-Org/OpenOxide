//! The socket listing that names processes, and the user lookup that goes with it.

use oxos::OsCli;
use oxos::exec::script::IntoCommand;
use oxos::exec::{CommandExecutor, LocalExecutor};

#[test]
fn listening_sockets_are_listed_with_their_processes() {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let command = OsCli::new(&executor).network().listen_ports_with_process().build_str();
    assert!(command.starts_with("ss "));
    assert!(command.contains("-ltnup"));
}

#[test]
fn process_users_asks_for_all_pids_at_once_without_headers() {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let builder = OsCli::new(&executor).network().process_users(&[1, 812]);
    let (program, args) = builder.command();
    assert_eq!(program, "ps");
    assert_eq!(args, ["-o", "pid=", "-o", "user:32=", "-p", "1,812"]);
}
