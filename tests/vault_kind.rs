use app::services::vault::{Connection, VaultKind, take_secret, test_connection};
use laravel::testing::prelude::*;

#[test]
fn vault_kinds_keep_their_stored_identifiers() {
    let ids = VaultKind::ALL.map(VaultKind::id);
    assert_eq!(
        ids,
        [
            "HASHICORP",
            "DOPPLER",
            "INFISICAL",
            "AWS",
            "AWS_PARAMETER_STORE",
            "AZURE",
            "SCALEWAY",
            "PHASE",
        ]
    );
    for kind in VaultKind::ALL {
        assert_eq!(VaultKind::parse(kind.id()), Some(kind));
    }
    assert_eq!(VaultKind::parse("doppler"), None);
}

#[test]
fn each_kind_moves_its_own_credential_out_of_the_config() {
    for (provider_type, key) in [
        ("HASHICORP", "token"),
        (" doppler ", "serviceToken"),
        ("INFISICAL", "clientSecret"),
        ("AWS", "secretAccessKey"),
        ("AWS_PARAMETER_STORE", "secretAccessKey"),
        ("AZURE", "clientSecret"),
        ("SCALEWAY", "secretKey"),
        ("PHASE", "token"),
        ("RETIRED", "token"),
    ] {
        let config = format!(r#"{{"{key}":"s3cr3t"}}"#);
        assert_eq!(
            take_secret(provider_type, Some(&config)),
            (Some("{}".to_string()), Some("s3cr3t".to_string())),
            "{provider_type}"
        );
    }
}

#[laravel::test]
async fn an_unknown_kind_is_refused(_app: Application) -> laravel::Result<()> {
    let error = test_connection(&Connection {
        provider_type: "retired",
        api_url: None,
        auth_token: "token",
        namespace: None,
        config_json: None,
    })
    .await
    .expect_err("unknown kind");
    assert_eq!(error, "Unsupported vault provider type RETIRED.");
    Ok(())
}
