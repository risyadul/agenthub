use super::*;

#[test]
fn version_gate_and_transactional_edit() {
    for kind in [Kind::Mcp, Kind::Hub] {
        for raw in [
            "",
            "schema_version = 2",
            "schema_version = 0",
            "schema_version = '1'",
        ] {
            assert!(matches!(
                Config::parse(kind, raw),
                Err(ConfigError::Version)
            ));
        }
    }
    let raw="# settings\nschema_version  =  1 # version\n[skills.overrides.Sql-Review]\nmanual_only  =   true # retain\n\n[memory] # future\nunknown  = 'keep'  # untouched\n";
    let mut hub = Config::parse(Kind::Hub, raw).unwrap();
    hub.set_value(
        &["skills", "overrides", "Sql-Review", "manual_only"],
        false.into(),
    )
    .unwrap();
    assert!(hub
        .edit(|doc| doc["schema_version"] = toml_edit::value(3))
        .is_err());
    assert_eq!(hub.document().to_string(), raw.replace("true", "false"));
}

#[test]
fn ids_are_portable() {
    for (kind, group) in [
        (Kind::Hub, "skills"),
        (Kind::Hub, "skills.overrides"),
        (Kind::Mcp, "servers"),
    ] {
        let raw = format!("schema_version=1\n[{group}.Sql-Review]\n[{group}.sql-review]");
        assert!(matches!(
            Config::parse(kind, &raw),
            Err(ConfigError::Collision)
        ));
        for id in ["bad space", "../x", "ü", "", "a.b", &"x".repeat(65)] {
            assert!(Config::parse(kind, &format!("schema_version=1\n[{group}.'{id}']")).is_err());
        }
    }
    validate_id(&"a_1-".repeat(16)).unwrap();
}

#[test]
fn typed_references_and_oauth_overrides() {
    assert_eq!(
        "secret://review/api_key".parse(),
        Ok(SecretUri::Secret {
            server: "review".into(),
            key: "api_key".into()
        })
    );
    assert_eq!("env://_API_1".parse(), Ok(SecretUri::Env("_API_1".into())));
    for value in [
        "env://",
        "env://9KEY",
        "env://A-B",
        "env://A/B",
        "secret:///x",
        "secret://s/",
        "secret://s/..",
        "secret://../x",
        "secret://s/a/b",
        "secret://s/%2e",
        "secret://s/a\\b",
        "vault://s/x",
    ] {
        assert!(value.parse::<SecretUri>().is_err());
    }
    let raw="schema_version = 1\n[servers.review]\ntransport = 'http'\nurl = 'https://example.invalid'\nauth = 'oauth' # native\n[servers.review.harnesses.demo]\ntransport = 'stdio'\nsecret_env = { KEY = 'env://KEY' }\n";
    let mut mcp = Config::parse(Kind::Mcp, raw).unwrap();
    mcp.edit(|doc| {
        doc["servers"]["review"]["url"] = toml_edit::value("https://example.invalid/mcp")
    })
    .unwrap();
    assert!(mcp
        .document()
        .to_string()
        .contains("auth = 'oauth' # native"));
    for bad in [
        raw.replace("'http'", "'stdio'"),
        raw.replace("env://KEY", "secret://s/.."),
    ] {
        assert!(Config::parse(Kind::Mcp, &bad).is_err());
    }
}

#[test]
fn r1_block_007_segment_bounds_and_rollback() {
    let max = "x".repeat(64);
    format!("secret://{max}/{max}")
        .parse::<SecretUri>()
        .unwrap();
    let raw = "schema_version = 1\n[servers.a.secret_env]\nKEY = 'env://KEY'\n";
    let mut config = Config::parse(Kind::Mcp, raw).unwrap();
    for bad in [
        format!("secret://{max}/x{max}"),
        format!("secret://x{max}/{max}"),
    ] {
        assert_eq!(bad.parse::<SecretUri>(), Err(ConfigError::Secret));
        assert_eq!(
            config.set_value(&["servers", "a", "secret_env", "KEY"], bad.into()),
            Err(ConfigError::Secret)
        );
        assert_eq!(config.document().to_string(), raw);
    }
}

#[test]
fn r1_block_008_effective_names() {
    let parse = |second: &str| {
        Config::parse(
            Kind::Mcp,
            &format!("schema_version=1\n[servers.a.harnesses.codex]\nname='Sql-Review'\n{second}"),
        )
    };
    for second in [
        "[servers.b.harnesses.codex]\nname='sql-review'",
        "[servers.sql-review]",
    ] {
        assert!(matches!(parse(second), Err(ConfigError::Collision)));
    }
    for second in [
        "[servers.b.harnesses.claude]\nname='sql-review'",
        "[servers.sql-review]\nharnesses=['claude']",
        "[servers.sql-review.harnesses.codex]\nenabled=false",
        "[servers.sql-review]\nexclude=['codex']",
    ] {
        parse(second).unwrap();
    }
}
