use super::*;

#[test]
fn pg_dump_backup_shape() {
    let cmd = PgDumpBuilder::new()
        .format_custom()
        .no_acl()
        .no_owner()
        .host("localhost")
        .username("app")
        .no_password()
        .database("orders")
        .build_str();
    assert_eq!(
        cmd,
        "pg_dump '-Fc' '--no-acl' '--no-owner' '-h' 'localhost' '-U' 'app' '--no-password' 'orders'"
    );
}

#[test]
fn credential_quote_cannot_break_out() {
    // Gate G3: `'` inside a username stays inside its token.
    let cmd = PgIsReadyBuilder::new().username("o'brien").build_str();
    assert_eq!(cmd, r#"pg_isready '-U' "o'brien""#);
}

#[test]
fn pg_restore_shape() {
    let cmd = PgRestoreBuilder::new()
        .username("app")
        .database("orders")
        .no_owner()
        .clean()
        .if_exists()
        .build_str();
    assert_eq!(cmd, "pg_restore '-U' 'app' '-d' 'orders' '-O' '--clean' '--if-exists'");
}

#[test]
fn psql_runs_one_command() {
    let psql = PsqlBuilder::new()
        .no_psqlrc()
        .host("127.0.0.1")
        .username("o'brien")
        .database("shop")
        .no_password()
        .command("SELECT 1");
    assert_eq!(
        psql.argv(),
        [
            "psql",
            "-X",
            "-h",
            "127.0.0.1",
            "-U",
            "o'brien",
            "-d",
            "shop",
            "-w",
            "-c",
            "SELECT 1"
        ]
    );
    assert_eq!(
        psql.build_str(),
        r#"psql '-X' '-h' '127.0.0.1' '-U' "o'brien" '-d' 'shop' '-w' '-c' 'SELECT 1'"#
    );
}
