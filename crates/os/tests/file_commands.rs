use oxos::OsCli;
use oxos::exec::{CommandExecutor, LocalExecutor};

fn owned(args: &[&str]) -> Vec<String> {
    args.iter().map(ToString::to_string).collect()
}

#[test]
fn delete_move_and_plain_copy_describe_their_argv() {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let os = OsCli::new(&executor);

    assert_eq!(
        os.file("/srv/a b.yml").delete().command(),
        ("rm", owned(&["-f", "/srv/a b.yml"]))
    );
    assert_eq!(
        os.file("/srv/a.yml.tmp").move_to("/srv/a.yml").force().command(),
        ("mv", owned(&["-f", "/srv/a.yml.tmp", "/srv/a.yml"]))
    );
    assert_eq!(
        os.file("/srv/a.yml")
            .copy("/srv/a.yml.bak")
            .force(false)
            .preserve(true)
            .command(),
        ("cp", owned(&["-p", "/srv/a.yml", "/srv/a.yml.bak"]))
    );
}
