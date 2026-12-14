//! Profile management over the in-memory store, and the environment
//! override. Never the real keychain.

use std::collections::HashMap;
use std::sync::Arc;

use ledgeline_fetcher::Error;
use ledgeline_fetcher::auth::{
    self, Credential, CredentialKind, INDEX_ACCOUNT, MemoryStore, Profile, ProfileStatus,
    ProfileSummary, Profiles, Secret, SecretStore, UnavailableStore,
};
use ledgeline_fetcher::config::ProfileName;
use ledgeline_fetcher::http::PreparedRequest;
use url::Url;

fn name(s: &str) -> ProfileName {
    ProfileName(s.into())
}

fn bearer(host: &str, token: &str) -> Profile {
    Profile::new(
        host,
        Credential::Bearer {
            token: Secret::new(token),
        },
    )
}

fn no_env(store: Arc<MemoryStore>) -> Profiles {
    Profiles::new(store as Arc<dyn SecretStore>).with_env(|_| None)
}

#[tokio::test]
async fn add_list_get_remove() {
    let store = Arc::new(MemoryStore::new());
    let profiles = no_env(Arc::clone(&store));
    assert!(profiles.list().await.expect("list").is_empty());

    profiles
        .add(&name("work"), &bearer("api.example.test", "t1"))
        .await
        .expect("add");
    profiles
        .add(
            &name("github"),
            &Profile::new(
                "api.github.com",
                Credential::Command {
                    argv: vec!["gh".into(), "auth".into(), "token".into()],
                },
            ),
        )
        .await
        .expect("add");
    // Replacing doesn't duplicate the name.
    profiles
        .add(&name("work"), &bearer("api.example.test", "t2"))
        .await
        .expect("replace");
    assert_eq!(
        profiles.list().await.expect("list"),
        vec![name("github"), name("work")]
    );
    assert_eq!(
        profiles.get(&name("work")).await.expect("get"),
        Some(bearer("api.example.test", "t2"))
    );

    // The stored value: kind, host and secret fields as JSON.
    let raw: serde_json::Value =
        serde_json::from_str(&store.raw("work").expect("item")).expect("json");
    assert_eq!(
        raw,
        serde_json::json!({"host": "api.example.test", "kind": "bearer", "token": "t2"})
    );
    let index: Vec<String> =
        serde_json::from_str(&store.raw(INDEX_ACCOUNT).expect("index")).expect("json");
    assert_eq!(index.len(), 2);

    profiles.remove(&name("work")).await.expect("remove");
    profiles.remove(&name("work")).await.expect("again is fine");
    assert_eq!(profiles.list().await.expect("list"), vec![name("github")]);
    assert_eq!(profiles.get(&name("work")).await.expect("get"), None);
    assert!(store.raw("work").is_none());
}

#[tokio::test]
async fn a_damaged_item_is_listed_and_refused_without_its_contents() {
    let store = Arc::new(MemoryStore::new());
    let profiles = no_env(Arc::clone(&store));
    profiles
        .add(&name("good"), &bearer("api.example.test", "t1"))
        .await
        .expect("add");
    profiles
        .add(&name("broken"), &bearer("api.example.test", "t2"))
        .await
        .expect("add");
    profiles
        .add(&name("unknown"), &bearer("api.example.test", "t3"))
        .await
        .expect("add");
    // Cut off mid-secret, not JSON at all, and a kind this build doesn't know:
    // serde's messages for these quote the item.
    let leaky = "sk_live_LEAKY";
    store
        .set(
            "broken",
            &format!(r#"{{"host":"api.example.test","kind":"bearer","token":"{leaky}"#),
        )
        .expect("set");
    store
        .set(
            "unknown",
            &format!(r#"{{"host":"h.test","kind":"{leaky}","token":"x"}}"#),
        )
        .expect("set");
    store.set("garbage", leaky).expect("set");
    store
        .set(
            INDEX_ACCOUNT,
            r#"["good","broken","unknown","garbage","gone"]"#,
        )
        .expect("set");

    let summaries = profiles.summaries().await.expect("summaries");
    let summary = |n: &str, status| ProfileSummary {
        name: name(n),
        status,
    };
    assert_eq!(
        summaries,
        vec![
            summary("broken", ProfileStatus::Damaged),
            summary("garbage", ProfileStatus::Damaged),
            summary("gone", ProfileStatus::Missing),
            summary(
                "good",
                ProfileStatus::Stored {
                    kind: CredentialKind::Bearer,
                    host: "api.example.test".into()
                }
            ),
            summary("unknown", ProfileStatus::Damaged),
        ]
    );
    assert!(!format!("{summaries:?}").contains("LEAKY"));

    for n in ["broken", "unknown", "garbage"] {
        for err in [
            profiles.get(&name(n)).await.expect_err("get"),
            profiles.resolve(&name(n)).await.expect_err("resolve"),
            profiles.login(&name(n)).await.expect_err("login"),
        ] {
            assert!(matches!(err, Error::Auth(_)), "{n}: {err}");
            assert_eq!(
                err.to_string(),
                format!(
                    "auth: the keychain item for profile \"{n}\" is damaged; remove \
                     the profile and add it again"
                )
            );
        }
    }

    // Removing it and adding it again fixes it; the others are untouched.
    profiles.remove(&name("broken")).await.expect("remove");
    profiles
        .add(&name("broken"), &bearer("api.example.test", "t4"))
        .await
        .expect("add");
    assert_eq!(
        profiles.get(&name("broken")).await.expect("get"),
        Some(bearer("api.example.test", "t4"))
    );
    assert_eq!(
        profiles.get(&name("good")).await.expect("get"),
        Some(bearer("api.example.test", "t1"))
    );
}

#[tokio::test]
async fn every_kind_round_trips_through_json() {
    let profiles = no_env(Arc::new(MemoryStore::new()));
    let kinds = [
        bearer("a.test", "t"),
        Profile::new(
            "b.test",
            Credential::Header {
                name: "X-Api-Key".into(),
                value: Secret::new("k"),
            },
        ),
        Profile::new(
            "c.test:8443",
            Credential::Basic {
                username: "u".into(),
                password: Secret::new("p"),
            },
        ),
        Profile::new(
            "d.test",
            Credential::Command {
                argv: vec!["op".into(), "read".into(), "op://v/i/f".into()],
            },
        ),
    ];
    for (i, profile) in kinds.iter().enumerate() {
        let n = name(&format!("p{i}"));
        profiles.add(&n, profile).await.expect("add");
        assert_eq!(profiles.resolve(&n).await.expect("resolve"), *profile);
    }
}

#[tokio::test]
async fn bad_names_and_unknown_profiles_are_refused() {
    let profiles = no_env(Arc::new(MemoryStore::new()));
    for bad in ["", ".profiles", "../x", "a b"] {
        let err = profiles
            .add(&name(bad), &bearer("a.test", "t"))
            .await
            .expect_err("bad name");
        assert!(matches!(err, Error::Auth(_)), "{bad}: {err}");
    }
    let err = profiles.resolve(&name("nope")).await.expect_err("missing");
    assert!(err.to_string().contains("auth add nope"), "{err}");
}

#[tokio::test]
async fn env_token_needs_its_host() {
    let store = Arc::new(MemoryStore::new());
    store
        .set(
            "my-gh",
            &serde_json::to_string(&bearer("stored.test", "stored")).expect("json"),
        )
        .expect("seed");
    let env: HashMap<&str, &str> = [
        ("LEDGELINE_FETCHER_TOKEN_MY_GH", "from-env"),
        ("LEDGELINE_FETCHER_HOST_MY_GH", "api.github.com"),
        ("LEDGELINE_FETCHER_TOKEN_LONELY", "orphan"),
    ]
    .into_iter()
    .collect();
    let lookup = move |k: &str| env.get(k).map(|v| (*v).to_string());
    let profiles = Profiles::new(Arc::clone(&store) as Arc<dyn SecretStore>).with_env(lookup);

    // The environment wins over the store.
    assert_eq!(
        profiles.resolve(&name("my-gh")).await.expect("env"),
        bearer("api.github.com", "from-env")
    );
    let err = profiles
        .resolve(&name("lonely"))
        .await
        .expect_err("no host");
    let msg = err.to_string();
    assert!(msg.contains("LEDGELINE_FETCHER_HOST_LONELY"), "{msg}");
    assert!(!msg.contains("orphan"), "never echoes the token");
}

#[tokio::test]
async fn unavailable_store_refuses_to_keep_profiles() {
    let profiles = Profiles::new(Arc::new(UnavailableStore)).with_env(|_| None);
    let err = profiles
        .add(&name("x"), &bearer("a.test", "t"))
        .await
        .expect_err("no store");
    assert!(err.to_string().contains("no secure storage"), "{err}");
}

#[tokio::test]
async fn apply_checks_host_and_scheme() {
    let profile = bearer("api.example.test", "t");
    let mut ok = PreparedRequest::get(Url::parse("https://API.example.test/x").expect("url"));
    auth::apply(&profile, &mut ok).await.expect("same host");
    assert!(ok.has_credentials());
    assert!(!format!("{ok:?}").contains("Bearer t"));
    assert!(!ok.without_credentials().has_credentials());

    let mut plain = PreparedRequest::get(Url::parse("http://api.example.test/x").expect("url"));
    assert!(auth::apply(&profile, &mut plain).await.is_err(), "no http");
    assert!(!plain.has_credentials());

    let mut other = PreparedRequest::get(Url::parse("https://evil.test/x").expect("url"));
    assert!(auth::apply(&profile, &mut other).await.is_err());
    assert!(!other.has_credentials());

    let mut lookalike =
        PreparedRequest::get(Url::parse("https://api.example.test.evil.test/").expect("url"));
    assert!(auth::apply(&profile, &mut lookalike).await.is_err());

    let local = bearer("localhost:8080", "t");
    let mut loopback = PreparedRequest::get(Url::parse("http://localhost:8080/").expect("url"));
    auth::apply(&local, &mut loopback)
        .await
        .expect("loopback http ok");
}
