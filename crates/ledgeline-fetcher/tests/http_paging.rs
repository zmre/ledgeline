//! Paging through a local server with the stream API.

use std::collections::HashMap;

use axum::Router;
use axum::extract::Query;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use futures::TryStreamExt;
use ledgeline_fetcher::config::{JsonPath, Paging};
use ledgeline_fetcher::http::{Client, Method, PreparedRequest, Response};
use ledgeline_fetcher::paging::pages;
use serde_json::{Value, json};
use url::Url;

async fn serve(app: Router) -> Url {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move { axum::serve(listener, app).await.expect("serve") });
    Url::parse(&format!("http://{addr}/")).expect("url")
}

fn items(r: &Response, path: &str) -> ledgeline_fetcher::Result<usize> {
    let body = r.json()?;
    Ok(
        ledgeline_fetcher::jsonpath::get(&body, &JsonPath(path.into()))
            .and_then(Value::as_array)
            .map_or(0, Vec::len),
    )
}

async fn collect(
    client: &Client,
    paging: Paging,
    first: PreparedRequest,
    path: &'static str,
) -> ledgeline_fetcher::Result<Vec<Value>> {
    pages(client, paging, first, move |r| items(r, path))
        .map_ok(|(_, r)| r.json().expect("json"))
        .try_collect()
        .await
}

type Params = Query<HashMap<String, String>>;

#[tokio::test]
async fn link_header_pages_until_no_next() {
    let app = Router::new().route(
        "/commits",
        get(|Query(q): Params| async move {
            let page: u32 = q.get("page").and_then(|p| p.parse().ok()).unwrap_or(1);
            let link = match page {
                1 => r#"</commits?q=x&page=2>; rel="next", </commits?q=x&page=3>; rel="last""#,
                2 => r#"</commits?q=x&page=1>; rel="prev", </commits?q=x&page=3>; rel="next""#,
                _ => r#"</commits?q=x&page=1>; rel="first""#,
            };
            ([("link", link)], json!({"items": [page]}).to_string())
        }),
    );
    let base = serve(app).await;
    let client = Client::new(None).expect("client");
    let first = PreparedRequest::get(base.join("commits").expect("join")).with_query("q", "x");
    let bodies = collect(&client, Paging::LinkHeader, first, "items")
        .await
        .expect("pages");
    let got: Vec<Value> = bodies.iter().map(|b| b["items"][0].clone()).collect();
    assert_eq!(got, vec![json!(1), json!(2), json!(3)]);
}

#[tokio::test]
async fn next_url_in_the_body() {
    let app = Router::new().route(
        "/tx",
        get(|Query(q): Params| async move {
            let start = q.get("start").cloned().unwrap_or_default();
            let next = if start.is_empty() {
                json!("/tx?start=b")
            } else {
                Value::Null
            };
            json!({"data": [start], "page": {"next": next}}).to_string()
        }),
    );
    let base = serve(app).await;
    let client = Client::new(None).expect("client");
    let bodies = collect(
        &client,
        Paging::NextUrl(JsonPath("page.next".into())),
        PreparedRequest::get(base.join("tx").expect("join")),
        "data",
    )
    .await
    .expect("pages");
    assert_eq!(bodies.len(), 2);
    assert_eq!(bodies[1]["data"][0], "b");
}

#[tokio::test]
async fn cursor_in_a_post_body() {
    let app = Router::new().route(
        "/search",
        post(|body: String| async move {
            let req: Value = serde_json::from_str(&body).unwrap_or_default();
            assert_eq!(req["filter"], "x", "the rest of the body is kept");
            let after = req["after"].as_u64().unwrap_or(0);
            let next = if after < 200 {
                json!({"next": {"after": after + 100}})
            } else {
                json!({})
            };
            json!({"results": [after], "paging": next}).to_string()
        }),
    );
    let base = serve(app).await;
    let client = Client::new(None).expect("client");
    let first = PreparedRequest::new(Method::POST, base.join("search").expect("join"))
        .with_json_body(&json!({"filter": "x"}));
    let paging = Paging::Cursor {
        path: JsonPath("paging.next.after".into()),
        param: "after".into(),
        more: None,
    };
    let bodies = collect(&client, paging, first, "results")
        .await
        .expect("pages");
    let got: Vec<Value> = bodies.iter().map(|b| b["results"][0].clone()).collect();
    assert_eq!(got, vec![json!(0), json!(100), json!(200)]);
}

#[tokio::test]
async fn page_numbers_stop_on_an_empty_page() {
    let app = Router::new().route(
        "/bills",
        get(|Query(q): Params| async move {
            let page: u32 = q.get("page").and_then(|p| p.parse().ok()).unwrap_or(99);
            let data: Vec<u32> = if page <= 2 { vec![page, page] } else { vec![] };
            json!(data).to_string()
        }),
    );
    let base = serve(app).await;
    let client = Client::new(None).expect("client");
    let bodies = collect(
        &client,
        Paging::PageNumber {
            param: "page".into(),
            start: 1,
        },
        PreparedRequest::get(base.join("bills").expect("join")),
        "$",
    )
    .await
    .expect("pages");
    assert_eq!(bodies, vec![json!([1, 1]), json!([2, 2]), json!([])]);
}

#[tokio::test]
async fn offsets_advance_by_records_received() {
    let app = Router::new().route(
        "/l",
        get(|Query(q): Params| async move {
            let offset: usize = q.get("offset").and_then(|p| p.parse().ok()).unwrap_or(0);
            let data: Vec<usize> = (offset..5).take(2).collect();
            json!({"rows": data}).to_string()
        }),
    );
    let base = serve(app).await;
    let client = Client::new(None).expect("client");
    let bodies = collect(
        &client,
        Paging::Offset {
            param: "offset".into(),
        },
        PreparedRequest::get(base.join("l").expect("join")),
        "rows",
    )
    .await
    .expect("pages");
    let all: Vec<Value> = bodies
        .iter()
        .flat_map(|b| b["rows"].as_array().cloned().unwrap_or_default())
        .collect();
    assert_eq!(all, (0..5).map(Value::from).collect::<Vec<_>>());
}

#[tokio::test]
async fn a_cursor_that_never_moves_is_an_error() {
    let app = Router::new().route(
        "/stuck",
        get(|| async { json!({"items": [1], "next": "same"}).to_string() }),
    );
    let base = serve(app).await;
    let client = Client::new(None).expect("client");
    let err = collect(
        &client,
        Paging::Cursor {
            path: JsonPath("next".into()),
            param: "cursor".into(),
            more: None,
        },
        PreparedRequest::get(base.join("stuck").expect("join")),
        "items",
    )
    .await
    .expect_err("loop");
    assert!(err.to_string().contains("same next page"), "{err}");
}

#[tokio::test]
async fn an_error_page_ends_the_stream_with_the_error() {
    let app = Router::new().route(
        "/l",
        get(|Query(q): Params| async move {
            if q.contains_key("page") && q["page"] == "2" {
                (StatusCode::UNAUTHORIZED, "bad token").into_response()
            } else {
                json!([1]).to_string().into_response()
            }
        }),
    );
    let base = serve(app).await;
    let client = Client::new(None).expect("client");
    let err = collect(
        &client,
        Paging::PageNumber {
            param: "page".into(),
            start: 1,
        },
        PreparedRequest::get(base.join("l").expect("join")),
        "$",
    )
    .await
    .expect_err("401");
    assert!(err.to_string().contains("401"), "{err}");
}
