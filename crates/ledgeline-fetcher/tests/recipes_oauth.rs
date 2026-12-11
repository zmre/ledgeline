//! The shipped Ramp and BILL recipes against fakes that answer as their
//! public docs describe, then through their rules files with hledger. This
//! checks the recipes and rules hang together; it can't check the real
//! APIs, which nobody here has an account for.

mod common;

use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{RawQuery, State};
use axum::http::HeaderMap;
use axum::routing::{get, post};
use common::{crate_dir, hledger, hledger_print, normalized};
use ledgeline_fetcher::auth::{Credential, MemoryStore, Profile, Profiles, Secret, SecretStore};
use ledgeline_fetcher::config::ProfileName;
use ledgeline_fetcher::oauth::{ClientAuth, ClientCredentials};
use ledgeline_fetcher::{Fetcher, Output, Recipe, RunOptions};
use serde_json::json;

#[derive(Default)]
struct Fake {
    addr: String,
    /// Each API request's query and `Authorization` header.
    seen: Mutex<Vec<(String, String)>>,
    /// Each token request's form body.
    token_forms: Mutex<Vec<String>>,
}

async fn token(State(f): State<Arc<Fake>>, body: String) -> String {
    f.token_forms.lock().expect("lock").push(body);
    json!({"access_token": "tok", "token_type": "Bearer", "expires_in": 3600}).to_string()
}

fn note(f: &Fake, query: Option<String>, headers: &HeaderMap) -> String {
    let query = query.unwrap_or_default();
    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    f.seen.lock().expect("lock").push((query.clone(), auth));
    query
}

async fn ramp_transactions(
    State(f): State<Arc<Fake>>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> String {
    let holder = json!({"first_name": "Ann", "last_name": "Lee", "department_name": "Ops"});
    if note(&f, query, &headers).contains("start=t2") {
        return json!({
            "data": [{
                "id": "t3", "state": "CLEARED", "user_transaction_time": "2026-01-07T19:30:00+00:00",
                "merchant_name": "Cafe; Bar", "amount": -12.5, "currency_code": "USD",
                "sk_category_name": "Restaurants", "memo": "Refund; lunch", "card_holder": holder
            }],
            "page": {"next": null}
        })
        .to_string();
    }
    json!({
        "data": [
            {
                "id": "t1", "state": "CLEARED", "user_transaction_time": "2026-01-05T15:00:00+00:00",
                "merchant_name": "Vanta", "amount": 90, "currency_code": "USD",
                "sk_category_name": "SaaS / Software", "memo": null, "card_holder": holder
            },
            {
                "id": "t2", "state": "PENDING", "user_transaction_time": "2026-01-06T10:00:00+00:00",
                "merchant_name": "Fuel Co", "amount": 40, "currency_code": "USD",
                "sk_category_name": "Fuel and gas", "memo": null, "card_holder": holder
            }
        ],
        "page": {"next": format!("http://{}/developer/v1/transactions?page_size=100&start=t2", f.addr)}
    })
    .to_string()
}

async fn bill_bills(
    State(f): State<Arc<Fake>>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> String {
    if note(&f, query, &headers).contains("page=p2") {
        return json!({
            "results": [{
                "id": "b2", "vendorName": "Acme Supply", "invoice": {"invoiceNumber": "A-9"},
                "dueDate": "2026-02-10", "amount": 5, "paymentStatus": "UNPAID",
                "createdTime": "2026-01-12T08:00:00.000+00:00", "archived": true
            }]
        })
        .to_string();
    }
    json!({
        "results": [{
            "id": "b1", "vendorName": "Acme Supply", "description": "Paper; toner",
            "invoice": {"invoiceNumber": "A-7", "invoiceDate": "2025-12-28"},
            "dueDate": "2026-01-27", "amount": 250.75, "paymentStatus": "UNPAID",
            "createdTime": "2026-01-03T17:00:00.000+00:00", "archived": false
        }],
        "nextPage": "p2"
    })
    .to_string()
}

async fn serve(app: impl FnOnce(Router<Arc<Fake>>) -> Router<Arc<Fake>>) -> Arc<Fake> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let fake = Arc::new(Fake {
        addr: listener.local_addr().expect("addr").to_string(),
        ..Fake::default()
    });
    let router = app(Router::new()).with_state(Arc::clone(&fake));
    tokio::spawn(async move { axum::serve(listener, router).await.expect("serve") });
    fake
}

async fn run(recipe: &Path, profile: (&str, Profile), url: String) -> Output {
    let store = Arc::new(MemoryStore::new());
    let profiles = Profiles::new(Arc::clone(&store) as Arc<dyn SecretStore>).with_env(|_| None);
    profiles
        .add(&ProfileName(profile.0.into()), &profile.1)
        .await
        .expect("add");
    let args: Vec<String> = [
        format!("@{}", recipe.display()),
        format!("--url={url}"),
        "--since=2026-01-01".into(),
        "--until=2026-01-31".into(),
        "--tz=utc".into(),
        "--no-cache".into(),
    ]
    .into();
    let recipe = Recipe::from_args(&args, &crate_dir()).expect("recipe");
    let out = Fetcher::new(profiles)
        .run(&recipe, &RunOptions::default())
        .await
        .expect("run");
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    out
}

fn creds(token_url: String, client_auth: ClientAuth, scope: Option<&str>) -> ClientCredentials {
    ClientCredentials {
        client_id: "id".into(),
        client_secret: Secret::new("secret"),
        token_url,
        scope: scope.map(str::to_string),
        client_auth,
        token_host: None,
    }
}

async fn printed(out: &Output, rules: &Path) -> Option<String> {
    let Some(bin) = hledger() else {
        eprintln!("skipped: no hledger on PATH (set LEDGELINE_HLEDGER to use one)");
        return None;
    };
    Some(normalized(
        &hledger_print(&bin, &out.to_csv().expect("csv"), rules).await,
    ))
}

#[tokio::test]
async fn ramp_transactions_recipe_and_rules() {
    let ramp = serve(|r| {
        r.route("/developer/v1/token", post(token))
            .route("/developer/v1/transactions", get(ramp_transactions))
    })
    .await;
    let profile = Profile::new(
        ramp.addr.clone(),
        Credential::ClientCredentials(creds(
            format!("http://{}/developer/v1/token", ramp.addr),
            ClientAuth::Basic,
            Some("transactions:read"),
        )),
    );
    let dir = crate_dir().join("recipes/ramp");
    let out = run(
        &dir.join("ramp-transactions.largs"),
        ("ramp", profile),
        format!("http://{}/developer/v1/transactions", ramp.addr),
    )
    .await;
    let seen = ramp.seen.lock().expect("lock").clone();
    assert_eq!(seen.len(), 2);
    assert!(
        seen[0].0.contains("from_date=2025-12-31T00%3A00%3A00Z")
            && seen[0].0.contains("page_size=100"),
        "{seen:?}"
    );
    assert!(
        seen.iter().all(|(_, auth)| auth == "Bearer tok"),
        "{seen:?}"
    );
    assert_eq!(
        ramp.token_forms.lock().expect("lock").clone(),
        ["grant_type=client_credentials&scope=transactions%3Aread"]
    );
    let Some(journal) = printed(&out, &dir.join("ramp-transactions.rules")).await else {
        return;
    };
    assert_eq!(
        journal,
        normalized(
            "\
2026-01-05 Vanta ; ramp:t1, category:SaaS / Software, cardholder:Ann Lee
expenses:unknown 90 USD
liabilities:ramp -90 USD

2026-01-07 Cafe, Bar | Refund, lunch ; ramp:t3, category:Restaurants, cardholder:Ann Lee
expenses:unknown -12.5 USD
liabilities:ramp 12.5 USD"
        )
    );
}

#[tokio::test]
async fn bill_bills_recipe_and_rules() {
    let auth = serve(|r| r.route("/authx/token", post(token))).await;
    let api = serve(|r| r.route("/connect/v3/bills", get(bill_bills))).await;
    let profile = Profile::new(
        api.addr.clone(),
        Credential::ClientCredentials(ClientCredentials {
            token_host: Some(auth.addr.clone()),
            ..creds(
                format!("http://{}/authx/token", auth.addr),
                ClientAuth::Body,
                None,
            )
        }),
    );
    let dir = crate_dir().join("recipes/bill");
    let out = run(
        &dir.join("bill-bills.largs"),
        ("bill", profile),
        format!("http://{}/connect/v3/bills", api.addr),
    )
    .await;
    let seen = api.seen.lock().expect("lock").clone();
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert!(
        seen[0]
            .0
            .contains("filters=createdTime%3Agte%3A%222025-12-31%22"),
        "{seen:?}"
    );
    assert!(seen[1].0.contains("page=p2"), "{seen:?}");
    assert_eq!(
        auth.token_forms.lock().expect("lock").clone(),
        ["grant_type=client_credentials&client_id=id&client_secret=secret"]
    );
    let Some(journal) = printed(&out, &dir.join("bill-bills.rules")).await else {
        return;
    };
    assert_eq!(
        journal,
        normalized(
            "\
2026-01-03=2025-12-28 Acme Supply | Paper, toner ; bill:b1, invoice:A-7, due:2026-01-27, payment:UNPAID
expenses:unknown $250.75
liabilities:accounts-payable $-250.75"
        )
    );
}

/// Both recipes parse as shipped, with the hosts their docs give.
#[test]
fn shipped_oauth_recipes_parse() {
    for (path, host) in [
        ("recipes/ramp/ramp-transactions.largs", "api.ramp.com"),
        ("recipes/bill/bill-bills.largs", "gateway.prod.bill.com"),
    ] {
        let args = vec![format!("@{}", crate_dir().join(path).display())];
        let recipe = Recipe::from_args(&args, &crate_dir()).expect(path);
        let url = recipe.request.url.as_ref().expect("url").0.clone();
        assert!(url.starts_with(&format!("https://{host}/")), "{url}");
        assert!(recipe.auth.is_some(), "{path}");
    }
}
