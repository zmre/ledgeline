//! The shipped Ramp, BILL, Stripe, Mercury and TriNet recipes against fakes that answer as
//! their public docs describe, then through their rules files with hledger.
//! This checks the recipes and rules hang together; it can't check the real
//! APIs, which haven't been run against.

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
use ledgeline_fetcher::oauth::{ClientAuth, ClientCredentials, TokenMethod};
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
                "merchant_name": "Cafe; Bar", "entity_amount": {"value": -1250, "currency": "USD"},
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
                "merchant_name": "Vanta", "entity_amount": {"value": 9000, "currency": "USD"},
                "sk_category_name": "SaaS / Software", "memo": null, "card_holder": holder
            },
            {
                "id": "t2", "state": "PENDING", "user_transaction_time": "2026-01-06T10:00:00+00:00",
                "merchant_name": "Fuel Co", "entity_amount": {"value": 4000, "currency": "USD"},
                "sk_category_name": "Fuel and gas", "memo": null, "card_holder": holder
            }
        ],
        "page": {"next": format!("http://{}/developer/v1/transactions?page_size=100&start=t2", f.addr)}
    })
    .to_string()
}

/// A Ramp bill as the bills list returns it, with the fields the recipes
/// read and a few they don't.
fn ramp_bill(id: &str, created: &str, lines: serde_json::Value) -> serde_json::Value {
    json!({
        "id": id, "created_at": created, "issued_at": "2025-12-28T00:00:00+00:00",
        "due_at": "2026-01-27T00:00:00+00:00", "accounting_date": "2025-12-28T00:00:00+00:00",
        "invoice_number": "INV-7", "memo": null, "status": "OPEN",
        "status_summary": "PAYMENT_SCHEDULED", "approval_status": "APPROVED",
        "amount": {"amount": 25075, "currency_code": "USD", "minor_unit_conversion_rate": 100},
        "vendor": {"id": "v1", "name": "Acme, Supply", "type": "BUSINESS"},
        "bill_owner": {"id": "u1", "first_name": "Ann", "last_name": "Lee"},
        "entity_id": "e1", "accounting_field_selections": [], "inventory_line_items": [],
        "applied_vendor_credits": [], "applied_early_payment_discount": null,
        "attachments": [], "invoice_urls": [], "line_items": lines,
        "payment": {"id": "pay1", "payment_method": "ACH", "payment_date": "2026-01-19T00:00:00+00:00",
                    "effective_date": null, "amount": {"amount": 25075, "currency_code": "USD"}},
        "paid_at": null
    })
}

fn coding(kind: &str, name: &str) -> serde_json::Value {
    json!({"id": format!("o-{name}"), "name": name, "external_id": "x",
           "category_info": {"id": "f", "name": kind, "type": kind}})
}

fn line(cents: i64, memo: Option<&str>, codes: serde_json::Value) -> serde_json::Value {
    json!({"id": format!("l{cents}"), "memo": memo,
           "amount": {"amount": cents, "currency_code": "USD", "minor_unit_conversion_rate": 100},
           "accounting_field_selections": codes})
}

/// Ramp's bills: three line items (GL coded first, after a department, and
/// not at all), none, and a rejected bill on the second page; or, asked for
/// paid bills, two payments.
async fn ramp_bills(
    State(f): State<Arc<Fake>>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> String {
    let query = note(&f, query, &headers);
    if query.contains("payment_status=PAID") {
        let mut ach = ramp_bill("b1", "2026-01-03T17:00:00+00:00", json!([]));
        ach["status"] = json!("PAID");
        ach["paid_at"] = json!("2026-01-20T15:00:00+00:00");
        ach["applied_early_payment_discount"] =
            json!({"amount": {"value": 500, "currency": "USD"}, "percentage": "2"});
        let mut card = ramp_bill("b2", "2026-01-05T10:00:00+00:00", json!([]));
        card["status"] = json!("PAID");
        card["paid_at"] = json!("2026-01-22T09:00:00+00:00");
        card["memo"] = json!("Q1; licences");
        card["payment"] = json!({"id": "pay2", "payment_method": "CARD", "payment_date": null,
                                 "amount": {"amount": 25075, "currency_code": "USD"}});
        return json!({"data": [ach, card], "page": {"next": null}}).to_string();
    }
    if query.contains("start=b2") {
        let mut rejected = ramp_bill("b3", "2026-01-06T10:00:00+00:00", json!([]));
        rejected["approval_status"] = json!("REJECTED");
        rejected["status_summary"] = json!("APPROVAL_REJECTED");
        return json!({"data": [rejected], "page": {"next": null}}).to_string();
    }
    let lines = json!([
        line(
            20000,
            Some("Paper; toner"),
            json!([
                coding("GL_ACCOUNT", "Office Supplies"),
                coding("COST_CENTER", "Ops")
            ])
        ),
        line(
            2575,
            None,
            json!([
                coding("COST_CENTER", "Ops"),
                coding("GL_ACCOUNT", "Software:Dev tools")
            ])
        ),
        line(2500, Some("Delivery"), json!([]))
    ]);
    let mut split = ramp_bill("b1", "2026-01-03T17:00:00+00:00", lines);
    split["memo"] = json!("Office restock");
    // Two inventory items, 50.00 between them, on top of the line items.
    split["amount"]["amount"] = json!(30075);
    split["inventory_line_items"] = json!([
        {"id": "i1", "amount": {"amount": 3000, "currency_code": "USD"}},
        {"id": "i2", "amount": {"amount": 2000, "currency_code": "USD"}}
    ]);
    split["accounting_field_selections"] = json!([coding("PROJECT", "Move")]);
    let mut pending = ramp_bill("b2", "2026-01-05T10:00:00+00:00", json!([]));
    pending["approval_status"] = json!("PENDING");
    pending["status_summary"] = json!("APPROVAL_PENDING");
    pending["invoice_number"] = json!("[A] 9");
    pending["payment"] = json!(null);
    json!({
        "data": [split, pending],
        "page": {"next": format!("http://{}/developer/v1/bills?page_size=100&start=b2", f.addr)}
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

/// Stripe's list: newest first, `has_more`, and the next page after the
/// last item's id.
async fn stripe_balance(
    State(f): State<Arc<Fake>>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> String {
    let version = headers
        .get("stripe-version")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let query = note(&f, query, &headers);
    f.seen
        .lock()
        .expect("lock")
        .push((format!("version={version}"), String::new()));
    let txn = |id: &str,
               created: i64,
               kind: &str,
               category: &str,
               amounts: (i64, i64, i64),
               currency: &str,
               description: Option<&str>,
               source: &str| {
        json!({
            "id": id, "object": "balance_transaction", "amount": amounts.0, "fee": amounts.1,
            "net": amounts.2, "currency": currency, "created": created, "available_on": created + 172_800,
            "description": description, "exchange_rate": null, "fee_details": [],
            "reporting_category": category, "source": source, "status": "available", "type": kind
        })
    };
    if query.contains("starting_after=txn_3") {
        return json!({
            "object": "list", "url": "/v1/balance_transactions", "has_more": false,
            "data": [
                // 2026-01-05 15:00 UTC: a card charge, gross 1,000.00.
                txn("txn_2", 1_767_625_200, "charge", "charge", (100_000, 2_930, 97_070), "usd", Some("Invoice 7; January"), "ch_1"),
                // 2026-01-04 09:00 UTC: a zero-decimal charge.
                txn("txn_1", 1_767_517_200, "charge", "charge", (5_000, 180, 4_820), "jpy", None, "ch_0")
            ]
        })
        .to_string();
    }
    json!({
        "object": "list", "url": "/v1/balance_transactions", "has_more": true,
        "data": [
            // 2026-01-08 00:30 UTC: the payout of the charge's net.
            txn("txn_5", 1_767_832_200, "payout", "payout", (-97_070, 0, -97_070), "usd", Some("STRIPE PAYOUT"), "po_1"),
            // 2026-01-07: a Stripe fee on its own (amount negative, fee 0).
            txn("txn_4", 1_767_772_800, "stripe_fee", "fee", (-500, 0, -500), "usd", Some("Billing - Usage Fee"), "fee_1"),
            // 2026-01-06: a partial refund.
            txn("txn_3", 1_767_686_400, "refund", "refund", (-2_000, 0, -2_000), "usd", Some("REFUND FOR CHARGE"), "re_1")
        ]
    })
    .to_string()
}

async fn mercury_transactions(
    State(f): State<Arc<Fake>>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> String {
    let txn = |id: &str, status: &str, kind: &str, amount: serde_json::Value, posted: &str| {
        json!({
            "id": id, "amount": amount, "createdAt": "2026-01-04T12:00:00Z", "postedAt": posted,
            "estimatedDeliveryDate": posted, "status": status, "kind": kind,
            "counterpartyId": "cp", "counterpartyName": "Acme; Co", "counterpartyNickname": null,
            "note": null, "externalMemo": null, "bankDescription": "ACME CO, INV 7",
            "mercuryCategory": null, "cardId": null, "details": null,
            "accountId": "acc-1", "dashboardLink": "https://app.mercury.com/x",
            "compliantWithReceiptPolicy": true, "hasGeneratedReceipt": false,
            "glAllocations": [], "attachments": [], "relatedTransactions": []
        })
    };
    if note(&f, query, &headers).contains("start_after=m2") {
        let mut card = txn(
            "m3",
            "sent",
            "debitCardTransaction",
            json!(-12.5),
            "2026-01-07T19:30:00Z",
        );
        card["counterpartyName"] = json!("Cafe");
        card["note"] = json!("Team; lunch");
        card["cardId"] = json!("card-9");
        card["mercuryCategory"] = json!("Restaurants");
        card["details"] = json!({"debitCardInfo": {"id": "card-9"}});
        return json!({"transactions": [card], "page": {"nextPage": null, "previousPage": "m2"}})
            .to_string();
    }
    let mut wire = txn(
        "m1",
        "sent",
        "incomingDomesticWire",
        json!(2500),
        "2026-01-05T15:00:00Z",
    );
    wire["externalMemo"] = json!("Invoice 7");
    json!({
        "transactions": [
            wire,
            txn("m2", "failed", "externalTransfer", json!(-40), "2026-01-06T10:00:00Z")
        ],
        "page": {"nextPage": "m2", "previousPage": null}
    })
    .to_string()
}

/// Unix seconds at `hour`:00 UTC on day `day` counted from 2026-01-01 (so
/// 32 is 1 February).
fn jan(day: i64, hour: i64) -> i64 {
    1_767_225_600 + (day - 1) * 86_400 + hour * 3_600
}

/// The query, after noting it and the `Stripe-Version` header (as its own
/// entry, `version=…`).
fn stripe_note(f: &Fake, query: Option<String>, headers: &HeaderMap) -> String {
    let version = headers
        .get("stripe-version")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let query = note(f, query, headers);
    f.seen
        .lock()
        .expect("lock")
        .push((format!("version={version}"), String::new()));
    query
}

/// An invoice line item as API version 2026-11-18.endive writes it.
fn stripe_line(
    id: &str,
    cents: i64,
    product: Option<&str>,
    description: &str,
) -> serde_json::Value {
    let pricing = product.map(|p| {
        json!({"type": "price_details", "unit_amount_decimal": cents.to_string(),
               "price_details": {"price": format!("price_{p}"), "product": p}})
    });
    json!({
        "id": id, "object": "line_item", "amount": cents, "currency": "usd",
        "description": description, "discount_amounts": [], "discountable": true,
        "discounts": [], "invoice": "in_x", "livemode": false, "metadata": {},
        "parent": null, "period": {"start": 0, "end": 0}, "pretax_credit_amounts": [],
        "pricing": pricing, "quantity": 1, "subtotal": cents, "taxes": []
    })
}

/// A finalized invoice, open, in USD, without tax or discounts.
fn stripe_invoice(
    id: &str,
    created: i64,
    finalized: Option<i64>,
    total: i64,
    lines: serde_json::Value,
) -> serde_json::Value {
    json!({
        "id": id, "object": "invoice", "number": format!("A1B2-{id}"), "customer": "cus_A",
        "customer_name": "Acme: Inc.", "customer_email": "ap@acme.example",
        "status": if finalized.is_some() { "open" } else { "draft" },
        "created": created, "currency": "usd", "due_date": jan(35, 0),
        "status_transitions": {"finalized_at": finalized, "paid_at": null,
                               "voided_at": null, "marked_uncollectible_at": null},
        "subtotal": total, "subtotal_excluding_tax": total, "total": total,
        "total_excluding_tax": total, "total_taxes": [], "total_discount_amounts": [],
        "total_pretax_credit_amounts": [], "amount_due": total, "amount_paid": 0,
        "amount_remaining": total,
        "lines": {"object": "list", "data": lines, "has_more": false,
                  "url": format!("/v1/invoices/{id}/lines")}
    })
}

/// Stripe's invoices: two products with a discount and exclusive tax, a
/// draft, then (page two) a void one with inclusive tax and no customer
/// name, and one with more lines than the list embeds.
async fn stripe_invoices(
    State(f): State<Arc<Fake>>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> String {
    let page = |data: Vec<serde_json::Value>, more: bool| {
        json!({"object": "list", "url": "/v1/invoices", "has_more": more, "data": data}).to_string()
    };
    if stripe_note(&f, query, &headers).contains("starting_after=in_2") {
        // Created 2026-01-07 09:00, finalized at once, voided on the 20th.
        // 100.00 plus 20.00 VAT inside the price.
        let mut void = stripe_invoice(
            "in_3",
            jan(7, 9),
            Some(jan(7, 9)),
            12_000,
            json!([stripe_line("il_4", 12_000, Some("prod_S"), "Support plan")]),
        );
        void["status"] = json!("void");
        void["status_transitions"]["voided_at"] = json!(jan(20, 0));
        void["customer"] = json!("cus_B");
        void["customer_name"] = json!(null);
        void["customer_email"] = json!("billing@beta.example");
        void["total_excluding_tax"] = json!(10_000);
        void["total_taxes"] = json!([{"amount": 2_000, "tax_behavior": "inclusive",
            "taxability_reason": "standard_rated", "taxable_amount": 10_000,
            "type": "tax_rate_details", "tax_rate_details": {"tax_rate": "txr_1"}}]);
        // Eleven lines, of which the list embeds ten: 500.00 in all.
        let lines: Vec<serde_json::Value> = (1..=10)
            .map(|i| stripe_line(&format!("il_g{i}"), 4_500, Some("prod_C"), "Hours"))
            .collect();
        let mut long = stripe_invoice("in_4", jan(8, 9), Some(jan(8, 10)), 50_000, json!(lines));
        long["customer"] = json!("cus_C");
        long["customer_name"] = json!("Gamma");
        long["lines"]["has_more"] = json!(true);
        return page(vec![void, long], false);
    }
    // Created 2026-01-04 10:00, finalized 2026-01-05 15:00: 800.00 of
    // consulting and 200.00 of support, 100.00 off, 8% tax on 900.00.
    let mut two = stripe_invoice(
        "in_1",
        jan(4, 10),
        Some(jan(5, 15)),
        97_200,
        json!([
            stripe_line("il_1", 80_000, Some("prod_C"), "Consulting; January"),
            stripe_line("il_2", 20_000, Some("prod_S"), "Support plan")
        ]),
    );
    two["subtotal"] = json!(100_000);
    two["total_excluding_tax"] = json!(90_000);
    two["total_discount_amounts"] = json!([{"amount": 10_000, "discount": "di_1"}]);
    two["total_taxes"] = json!([{"amount": 7_200, "tax_behavior": "exclusive",
        "taxability_reason": "standard_rated", "taxable_amount": 90_000,
        "type": "tax_rate_details", "tax_rate_details": {"tax_rate": "txr_2"}}]);
    let draft = stripe_invoice(
        "in_2",
        jan(6, 9),
        None,
        3_000,
        json!([
            stripe_line("il_3a", 2_000, Some("prod_C"), "Consulting"),
            stripe_line("il_3b", 1_000, None, "Expenses")
        ]),
    );
    page(vec![two, draft], true)
}

/// A charge with its customer and balance transaction expanded.
fn stripe_charge(
    id: &str,
    created: i64,
    status: &str,
    customer: serde_json::Value,
    billing: (&str, &str),
    amounts: Option<(i64, i64, i64)>,
) -> serde_json::Value {
    let txn = amounts.map(|(gross, fee, net)| {
        json!({"id": format!("txn_{id}"), "object": "balance_transaction", "amount": gross,
               "fee": fee, "net": net, "currency": "usd", "created": created,
               "reporting_category": "charge", "status": "available", "type": "charge"})
    });
    json!({
        "id": id, "object": "charge", "amount": amounts.map_or(5_000, |a| a.0),
        "amount_captured": amounts.map_or(0, |a| a.0), "amount_refunded": 0,
        "balance_transaction": txn, "captured": amounts.is_some(), "created": created,
        "currency": "usd", "customer": customer, "description": null,
        "billing_details": {"name": billing.0, "email": billing.1, "address": null,
                            "phone": null, "tax_id": null},
        "paid": status == "succeeded", "payment_intent": format!("pi_{id}"),
        "refunded": false, "status": status
    })
}

/// Stripe's charges: an invoice paid by card, a bank debit still pending
/// from someone without a customer account, a failed card and an
/// uncaptured authorisation.
async fn stripe_charges(
    State(f): State<Arc<Fake>>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> String {
    stripe_note(&f, query, &headers);
    let acme = json!({"id": "cus_A", "object": "customer", "name": "Acme: Inc.",
                      "email": "ap@acme.example"});
    let mut paid = stripe_charge(
        "ch_1",
        jan(8, 12),
        "succeeded",
        acme.clone(),
        ("A. Person", "a@acme.example"),
        Some((97_200, 2_849, 94_351)),
    );
    paid["description"] = json!("Payment for Invoice; A1B2-in_1");
    json!({
        "object": "list", "url": "/v1/charges", "has_more": false,
        "data": [
            paid,
            stripe_charge("py_2", jan(9, 8), "pending", json!(null),
                          ("Walk; In", "walkin@example.com"), Some((5_000, 40, 4_960))),
            stripe_charge("ch_3", jan(9, 9), "failed", acme.clone(), ("A. Person", ""), None),
            stripe_charge("ch_4", jan(9, 10), "succeeded", acme, ("A. Person", ""), None)
        ]
    })
    .to_string()
}

/// Stripe's payouts: paid, failed, on the way, and one arriving after the
/// range.
async fn stripe_payouts(
    State(f): State<Arc<Fake>>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> String {
    stripe_note(&f, query, &headers);
    let payout = |id: &str, status: &str, cents: i64, created: i64, arrival: i64| {
        json!({
            "id": id, "object": "payout", "amount": cents, "currency": "usd",
            "arrival_date": arrival, "created": created, "automatic": true,
            "balance_transaction": format!("txn_{id}"), "description": "STRIPE PAYOUT",
            "method": "standard", "type": "bank_account", "status": status,
            "statement_descriptor": null, "source_type": "card",
            "trace_id": {"status": "pending", "value": null}
        })
    };
    let mut paid = payout("po_1", "paid", 94_351, jan(8, 0), jan(10, 0));
    paid["trace_id"] = json!({"status": "supported", "value": "TRACE1"});
    json!({
        "object": "list", "url": "/v1/payouts", "has_more": false,
        "data": [
            paid,
            payout("po_2", "failed", 1_000, jan(9, 0), jan(11, 0)),
            payout("po_3", "in_transit", 4_960, jan(28, 0), jan(30, 0)),
            payout("po_4", "pending", 2_000, jan(31, 0), jan(36, 0))
        ]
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
        token_method: TokenMethod::Post,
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
expenses:unknown 90.00 USD
liabilities:ramp -90.00 USD

2026-01-07 Cafe, Bar | Refund, lunch ; ramp:t3, category:Restaurants, cardholder:Ann Lee
expenses:unknown -12.50 USD
liabilities:ramp 12.50 USD"
        )
    );
}

async fn ramp_profile(ramp: &Fake) -> Profile {
    Profile::new(
        ramp.addr.clone(),
        Credential::ClientCredentials(creds(
            format!("http://{}/developer/v1/token", ramp.addr),
            ClientAuth::Basic,
            Some("transactions:read bills:read"),
        )),
    )
}

#[tokio::test]
async fn ramp_bills_recipe_and_rules() {
    let ramp = serve(|r| {
        r.route("/developer/v1/token", post(token))
            .route("/developer/v1/bills", get(ramp_bills))
    })
    .await;
    let dir = crate_dir().join("recipes/ramp");
    let out = run(
        &dir.join("ramp-bills.largs"),
        ("ramp", ramp_profile(&ramp).await),
        format!("http://{}/developer/v1/bills", ramp.addr),
    )
    .await;
    let seen = ramp.seen.lock().expect("lock").clone();
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert!(
        seen[0]
            .0
            .contains("from_created_at=2025-12-31T00%3A00%3A00Z")
            && seen[0].0.contains("page_size=100")
            && !seen[0].0.contains("payment_status"),
        "{seen:?}"
    );
    assert!(seen[1].0.contains("start=b2"), "{seen:?}");
    assert!(
        seen.iter().all(|(_, auth)| auth == "Bearer tok"),
        "{seen:?}"
    );
    assert_eq!(
        ramp.token_forms.lock().expect("lock").clone(),
        ["grant_type=client_credentials&scope=transactions%3Aread+bills%3Aread"]
    );
    let Some(journal) = printed(&out, &dir.join("ramp-bills.rules")).await else {
        return;
    };
    assert_eq!(
        journal,
        normalized(
            "\
2026-01-03=2025-12-28 Acme, Supply | Office restock ; ramp:b1, vendor:Acme- Supply, invoice:INV-7, due:2026-01-27, payment:OPEN, status:PAYMENT_SCHEDULED, approval:APPROVED, method:ACH, owner:Ann Lee, entity:e1, coding:Move
liabilities:accounts-payable -300.75 USD
expenses:Office Supplies 200.00 USD ; Paper- toner, coding:Office Supplies, coding:Ops
expenses:Software:Dev tools 25.75 USD ; coding:Ops, coding:Software:Dev tools
expenses:unknown 25.00 USD ; Delivery
expenses:unknown 50.00 USD ; inventory:i1 i2

2026-01-05=2025-12-28 Acme, Supply ; ramp:b2, vendor:Acme- Supply, invoice:A 9, due:2026-01-27, payment:OPEN, status:APPROVAL_PENDING, approval:PENDING, method:, owner:Ann Lee, entity:e1
liabilities:accounts-payable -250.75 USD
expenses:unknown 250.75 USD"
        )
    );
}

#[tokio::test]
async fn ramp_bill_payments_recipe_and_rules() {
    let ramp = serve(|r| {
        r.route("/developer/v1/token", post(token))
            .route("/developer/v1/bills", get(ramp_bills))
    })
    .await;
    let dir = crate_dir().join("recipes/ramp");
    let out = run(
        &dir.join("ramp-bill-payments.largs"),
        ("ramp", ramp_profile(&ramp).await),
        format!("http://{}/developer/v1/bills", ramp.addr),
    )
    .await;
    let seen = ramp.seen.lock().expect("lock").clone();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert!(
        seen[0].0.contains("payment_status=PAID")
            && seen[0].0.contains("from_paid_at=2025-12-31T00%3A00%3A00Z"),
        "{seen:?}"
    );
    let Some(journal) = printed(&out, &dir.join("ramp-bill-payments.rules")).await else {
        return;
    };
    assert_eq!(
        journal,
        normalized(
            "\
2026-01-20=2026-01-19 Acme, Supply | paid ; ramp:b1, vendor:Acme- Supply, invoice:INV-7, method:ACH, payment:pay1, payment_ref:, paid:250.75 USD, entity:e1
liabilities:accounts-payable 250.75 USD
assets:bank:checking -250.75 USD
income:discounts -5.00 USD
assets:bank:checking 5.00 USD

2026-01-22 Acme, Supply | paid | Q1, licences ; ramp:b2, vendor:Acme- Supply, invoice:INV-7, method:CARD, payment:pay2, payment_ref:, paid:250.75 USD, entity:e1
liabilities:accounts-payable 250.75 USD
liabilities:ramp -250.75 USD"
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

/// The recipes parse as shipped, with the hosts their docs give.
#[test]
fn shipped_oauth_recipes_parse() {
    for (path, host) in [
        ("recipes/ramp/ramp-transactions.largs", "api.ramp.com"),
        ("recipes/ramp/ramp-bills.largs", "api.ramp.com"),
        ("recipes/ramp/ramp-bill-payments.largs", "api.ramp.com"),
        ("recipes/bill/bill-bills.largs", "gateway.prod.bill.com"),
        ("recipes/stripe/stripe-balance.largs", "api.stripe.com"),
        ("recipes/stripe/stripe-invoices.largs", "api.stripe.com"),
        ("recipes/stripe/stripe-payments.largs", "api.stripe.com"),
        ("recipes/stripe/stripe-payouts.largs", "api.stripe.com"),
        (
            "recipes/mercury/mercury-transactions.largs",
            "api.mercury.com",
        ),
        ("recipes/trinet/trinet-payruns.largs", "api.trinet.com"),
    ] {
        let args = vec![format!("@{}", crate_dir().join(path).display())];
        let recipe = Recipe::from_args(&args, &crate_dir()).expect(path);
        let url = recipe.request.url.as_ref().expect("url").0.clone();
        assert!(url.starts_with(&format!("https://{host}/")), "{url}");
        assert!(recipe.auth.is_some(), "{path}");
    }
}

/// TriNet's token call is a GET, answered Apigee-style.
async fn trinet_token(State(f): State<Arc<Fake>>, RawQuery(query): RawQuery) -> String {
    f.token_forms
        .lock()
        .expect("lock")
        .push(query.unwrap_or_default());
    json!({"access_token": "tok", "token_type": "BearerToken", "expires_in": "3599"}).to_string()
}

/// A made-up pay run list: TriNet's schema is unpublished.
async fn trinet_payruns(
    State(f): State<Arc<Fake>>,
    axum::extract::Path(company): axum::extract::Path<String>,
    headers: HeaderMap,
) -> String {
    let grant = headers
        .get("grant_type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    note(&f, Some(format!("{company} {grant}")), &headers);
    json!({"data": [{"payrunId": "pr1", "checkDate": "2026-01-15"}]}).to_string()
}

/// The TriNet recipe is a starting point with guessed fields, so only its
/// request is checked: the company var in the path, the extra header and
/// the GET token. Its rules file is checked with made-up CSV columns.
#[tokio::test]
async fn trinet_payruns_recipe_asks_as_trinet_documents() {
    let trinet = serve(|r| {
        r.route("/oauth/accesstoken", get(trinet_token))
            .route("/v1/payroll/{company}/payruns", get(trinet_payruns))
    })
    .await;
    let profile = Profile::new(
        trinet.addr.clone(),
        Credential::ClientCredentials(ClientCredentials {
            token_method: TokenMethod::Get,
            ..creds(
                format!("http://{}/oauth/accesstoken", trinet.addr),
                ClientAuth::Basic,
                None,
            )
        }),
    );
    let store = Arc::new(MemoryStore::new());
    let profiles = Profiles::new(Arc::clone(&store) as Arc<dyn SecretStore>).with_env(|_| None);
    profiles
        .add(&ProfileName("trinet".into()), &profile)
        .await
        .expect("add");
    let recipe_file = crate_dir().join("recipes/trinet/trinet-payruns.largs");
    let args: Vec<String> = [
        format!("@{}", recipe_file.display()),
        format!(
            "--url=http://{}/v1/payroll/${{company}}/payruns",
            trinet.addr
        ),
        "--var=company=C1".into(),
        "--no-cache".into(),
    ]
    .into();
    let recipe = Recipe::from_args(&args, &crate_dir()).expect("recipe");
    let found = Fetcher::new(profiles)
        .columns(&recipe, &RunOptions::default())
        .await
        .expect("columns");
    let paths: Vec<_> = found.fields.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["payrunId", "checkDate"]);
    assert_eq!(
        trinet.token_forms.lock().expect("lock").clone(),
        ["grant_type=client_credentials"]
    );
    assert_eq!(
        trinet.seen.lock().expect("lock").clone(),
        [(
            "C1 client_credentials".to_string(),
            "Bearer tok".to_string()
        )]
    );

    let Some(bin) = hledger() else {
        eprintln!("skipped: no hledger on PATH (set LEDGELINE_HLEDGER to use one)");
        return;
    };
    let csv = "date,id,salaries,employer_tax,benefits,fees,workers_comp,commission,total\n\
               2026-01-15,pr1,30.00,2.00,8.00,1.50,0.50,3.00,45.00\n\
               2026-01-30,pr2,30.00,2.00,8.00,1.50,0,,41.50\n";
    let rules = crate_dir().join("recipes/trinet/trinet-payruns.rules");
    assert_eq!(
        normalized(&hledger_print(&bin, csv.as_bytes(), &rules).await),
        normalized(
            "\
2026-01-15 Payroll ; trinet:pr1
liabilities:accounts-payable $-45.00
expenses:people-costs:wages-salaries $30.00
expenses:people-costs:payroll-tax $2.00
expenses:people-costs:benefits $8.00
expenses:people-costs:payroll-processing-fees $1.50
expenses:people-costs:payroll-processing-fees $0.50
expenses:people-costs:sales-commission $3.00

2026-01-30 Payroll ; trinet:pr2
liabilities:accounts-payable $-41.50
expenses:people-costs:wages-salaries $30.00
expenses:people-costs:payroll-tax $2.00
expenses:people-costs:benefits $8.00
expenses:people-costs:payroll-processing-fees $1.50"
        )
    );
}

#[tokio::test]
async fn stripe_balance_recipe_and_rules() {
    let stripe = serve(|r| r.route("/v1/balance_transactions", get(stripe_balance))).await;
    let profile = Profile::new(
        stripe.addr.clone(),
        Credential::Bearer {
            token: Secret::new("rk_test_fake"),
        },
    );
    let dir = crate_dir().join("recipes/stripe");
    let out = run(
        &dir.join("stripe-balance.largs"),
        ("stripe", profile),
        format!("http://{}/v1/balance_transactions", stripe.addr),
    )
    .await;
    let seen = stripe.seen.lock().expect("lock").clone();
    // Two pages, each noted with its query and then its Stripe-Version.
    assert_eq!(seen.len(), 4, "{seen:?}");
    // 2026-01-01 less a day, at midnight UTC.
    assert!(
        seen[0].0.contains("created%5Bgte%5D=1767139200") && seen[0].0.contains("limit=100"),
        "{seen:?}"
    );
    assert!(!seen[0].0.contains("starting_after"), "{seen:?}");
    assert!(seen[2].0.contains("starting_after=txn_3"), "{seen:?}");
    assert_eq!(seen[1].0, "version=2026-11-18.endive");
    assert_eq!(seen[0].1, "Bearer rk_test_fake");
    assert_eq!(seen[2].1, "Bearer rk_test_fake");
    let csv = String::from_utf8(out.to_csv().expect("csv")).expect("utf8");
    // Only what Stripe sent: the accounts are the rules file's.
    assert_eq!(
        csv,
        "date,id,type,category,gross,fee,net,cur,state,memo,source\n\
         2026-01-04,txn_1,charge,charge,5000,180,4820,JPY,available,,ch_0\n\
         2026-01-05,txn_2,charge,charge,1000.00,29.30,970.70,USD,available,\"Invoice 7, January\",ch_1\n\
         2026-01-06,txn_3,refund,refund,-20.00,0.00,-20.00,USD,available,REFUND FOR CHARGE,re_1\n\
         2026-01-07,txn_4,stripe_fee,fee,-5.00,0.00,-5.00,USD,available,Billing - Usage Fee,fee_1\n\
         2026-01-08,txn_5,payout,payout,-970.70,0.00,-970.70,USD,available,STRIPE PAYOUT,po_1\n"
    );
    let Some(journal) = printed(&out, &dir.join("stripe-balance.rules")).await else {
        return;
    };
    assert_eq!(
        journal,
        normalized(
            "\
2026-01-04 Stripe | charge ; stripe:txn_1, type:charge, source:ch_0, status:available
assets:stripe 4820 JPY
revenue:sales -5000 JPY
expenses:fees:stripe 180 JPY

2026-01-05 Stripe | Invoice 7, January ; stripe:txn_2, type:charge, source:ch_1, status:available
assets:stripe 970.70 USD
revenue:sales -1000.00 USD
expenses:fees:stripe 29.30 USD

2026-01-06 Stripe | REFUND FOR CHARGE ; stripe:txn_3, type:refund, source:re_1, status:available
assets:stripe -20.00 USD
revenue:sales:refunds 20.00 USD

2026-01-07 Stripe | Billing - Usage Fee ; stripe:txn_4, type:stripe_fee, source:fee_1, status:available
assets:stripe -5.00 USD
expenses:fees:stripe 5.00 USD

2026-01-08 Stripe | STRIPE PAYOUT ; stripe:txn_5, type:payout, source:po_1, status:available
assets:stripe -970.70 USD
assets:bank:checking 970.70 USD"
        )
    );
}

#[tokio::test]
async fn mercury_transactions_recipe_and_rules() {
    let mercury = serve(|r| r.route("/api/v1/transactions", get(mercury_transactions))).await;
    let profile = Profile::new(
        mercury.addr.clone(),
        Credential::Bearer {
            token: Secret::new("secret-token:mercury_test_fake"),
        },
    );
    let dir = crate_dir().join("recipes/mercury");
    let out = run(
        &dir.join("mercury-transactions.largs"),
        ("mercury", profile),
        format!("http://{}/api/v1/transactions", mercury.addr),
    )
    .await;
    let seen = mercury.seen.lock().expect("lock").clone();
    assert_eq!(seen.len(), 2, "{seen:?}");
    // The range, widened by a day at each end.
    assert!(
        seen[0].0.contains("postedStart=2025-12-31")
            && seen[0].0.contains("postedEnd=2026-02-01")
            && seen[0].0.contains("limit=1000"),
        "{seen:?}"
    );
    assert!(!seen[0].0.contains("start_after"), "{seen:?}");
    assert!(seen[1].0.contains("start_after=m2"), "{seen:?}");
    assert!(
        seen.iter()
            .all(|(_, auth)| auth == "Bearer secret-token:mercury_test_fake"),
        "{seen:?}"
    );
    let Some(journal) = printed(&out, &dir.join("mercury-transactions.rules")).await else {
        return;
    };
    assert_eq!(
        journal,
        normalized(
            "\
2026-01-05 Acme, Co | Invoice 7 ; mercury:m1, kind:incomingDomesticWire, status:sent, account:acc-1, bank:ACME CO- INV 7
assets:bank:mercury 2500 USD
income:unknown -2500 USD

2026-01-07 Cafe | Team, lunch ; mercury:m3, kind:debitCardTransaction, status:sent, account:acc-1, card:card-9, bank:ACME CO- INV 7
assets:bank:mercury -12.5 USD
expenses:unknown 12.5 USD"
        )
    );
}

fn stripe_profile(stripe: &Fake) -> Profile {
    Profile::new(
        stripe.addr.clone(),
        Credential::Bearer {
            token: Secret::new("rk_test_fake"),
        },
    )
}

#[tokio::test]
async fn stripe_invoices_recipe_and_rules() {
    let stripe = serve(|r| r.route("/v1/invoices", get(stripe_invoices))).await;
    let dir = crate_dir().join("recipes/stripe");
    let out = run(
        &dir.join("stripe-invoices.largs"),
        ("stripe", stripe_profile(&stripe)),
        format!("http://{}/v1/invoices", stripe.addr),
    )
    .await;
    let seen = stripe.seen.lock().expect("lock").clone();
    // Two pages, each noted with its query and then its Stripe-Version.
    assert_eq!(seen.len(), 4, "{seen:?}");
    assert!(
        seen[0].0.contains("created%5Bgte%5D=1767139200") && seen[0].0.contains("limit=100"),
        "{seen:?}"
    );
    assert!(seen[2].0.contains("starting_after=in_2"), "{seen:?}");
    assert_eq!(seen[1].0, "version=2026-11-18.endive");
    assert_eq!(seen[0].1, "Bearer rk_test_fake");
    let csv = String::from_utf8(out.to_csv().expect("csv")).expect("utf8");
    // Only what Stripe sent: the draft is in the CSV, for the rules to skip.
    assert!(csv.starts_with(
        "nrows,group,date,id,inv,customer,name,name_acct,email,email_acct,state,finalized,\
         voided,due,total,excl,tax,taxkinds,discount,cur,more,lamount,product,ldesc\n"
    ));
    assert!(
        csv.contains(
            "2,in_2,2026-01-06,in_2,A1B2-in_2,cus_A,Acme: Inc.,Acme- Inc.,ap@acme.example,\
             ap@acme.example,draft,,,2026-02-04,30.00,30.00,0.00,,0.00,USD,false,10.00,,Expenses\n"
        ),
        "{csv}"
    );
    let Some(journal) = printed(&out, &dir.join("stripe-invoices.rules")).await else {
        return;
    };
    let expected = "\
2026-01-05 Acme: Inc. | Stripe Invoice ; stripe:in_1, invoice:A1B2-in_1, customer:cus_A, status:open, due:2026-02-04
assets:receivable:Acme- Inc. 972.00 USD
revenue:sales -800.00 USD ; Consulting- January, product:prod_C
revenue:sales -200.00 USD ; Support plan, product:prod_S
liabilities:sales-tax -72.00 USD
revenue:sales:discounts 100.00 USD

2026-01-07 billing@beta.example | Stripe Invoice ; stripe:in_3, invoice:A1B2-in_3, customer:cus_B, status:void, due:2026-02-04, voided:2026-01-20
assets:receivable:billing@beta.example 120.00 USD
revenue:sales -120.00 USD ; Support plan, product:prod_S
liabilities:sales-tax -20.00 USD
revenue:sales 20.00 USD ; tax included in the prices

2026-01-08 Gamma | Stripe Invoice ; stripe:in_4, invoice:A1B2-in_4, customer:cus_C, status:open, due:2026-02-04
assets:receivable:Gamma 500.00 USD
revenue:sales -500.00 USD ; more line items than Stripe lists inline";
    assert_eq!(journal, normalized(expected));

    // The rules file's own example, uncommented: one product to its own
    // revenue account, on whichever row it lands.
    let mapped = tempfile::tempdir().expect("tempdir");
    let rules = mapped.path().join("stripe-invoices.rules");
    let shipped = std::fs::read_to_string(dir.join("stripe-invoices.rules")).expect("rules");
    std::fs::write(
        &rules,
        format!(
            "{shipped}\nif %product ^prod_S$\n account2 revenue:sales:support\n\
             if %product_2 ^prod_S$\n account3 revenue:sales:support\n\
             if %ldesc consulting\n account2 revenue:sales:consulting\n"
        ),
    )
    .expect("write rules");
    let journal = printed(&out, &rules).await.expect("hledger");
    assert!(
        journal.contains(
            "revenue:sales:consulting -800.00 USD ; Consulting- January, product:prod_C\n\
             revenue:sales:support -200.00 USD ; Support plan, product:prod_S"
        ),
        "{journal}"
    );
    assert!(
        journal.contains("revenue:sales:support -120.00 USD ; Support plan, product:prod_S"),
        "{journal}"
    );
}

#[tokio::test]
async fn stripe_payments_recipe_and_rules() {
    let stripe = serve(|r| r.route("/v1/charges", get(stripe_charges))).await;
    let dir = crate_dir().join("recipes/stripe");
    let out = run(
        &dir.join("stripe-payments.largs"),
        ("stripe", stripe_profile(&stripe)),
        format!("http://{}/v1/charges", stripe.addr),
    )
    .await;
    let seen = stripe.seen.lock().expect("lock").clone();
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert!(
        seen[0].0.contains("created%5Bgte%5D=1767139200")
            && seen[0].0.contains("expand%5B%5D=data.customer")
            && seen[0].0.contains("expand%5B%5D=data.balance_transaction")
            && seen[0].0.contains("limit=100"),
        "{seen:?}"
    );
    assert_eq!(seen[1].0, "version=2026-11-18.endive");
    let Some(journal) = printed(&out, &dir.join("stripe-payments.rules")).await else {
        return;
    };
    assert_eq!(
        journal,
        normalized(
            "\
2026-01-08 Acme: Inc. | Stripe Paid ; stripe:ch_1, customer:cus_A, status:succeeded, txn:txn_ch_1, paid:972.00 USD, memo:Payment for Invoice- A1B2-in_1
assets:stripe 943.51 USD
expenses:fees:stripe 28.49 USD
assets:receivable:Acme- Inc. -972.00 USD

2026-01-09 Walk, In | Stripe Paid ; stripe:py_2, customer:, status:pending, txn:txn_py_2, paid:50.00 USD
assets:stripe 49.60 USD
expenses:fees:stripe 0.40 USD
revenue:sales -50.00 USD"
        )
    );
}

#[tokio::test]
async fn stripe_payouts_recipe_and_rules() {
    let stripe = serve(|r| r.route("/v1/payouts", get(stripe_payouts))).await;
    let dir = crate_dir().join("recipes/stripe");
    let out = run(
        &dir.join("stripe-payouts.largs"),
        ("stripe", stripe_profile(&stripe)),
        format!("http://{}/v1/payouts", stripe.addr),
    )
    .await;
    let seen = stripe.seen.lock().expect("lock").clone();
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert!(
        seen[0].0.contains("arrival_date%5Bgte%5D=1767139200") && seen[0].0.contains("limit=100"),
        "{seen:?}"
    );
    let Some(journal) = printed(&out, &dir.join("stripe-payouts.rules")).await else {
        return;
    };
    // po_2 failed; po_4 arrives after the range, so a later run takes it.
    assert_eq!(
        journal,
        normalized(
            "\
2026-01-10 Stripe | Payout | STRIPE PAYOUT ; stripe:po_1, status:paid, method:standard, created:2026-01-08, trace:TRACE1
assets:bank:checking 943.51 USD
assets:stripe -943.51 USD

2026-01-30 Stripe | Payout | STRIPE PAYOUT ; stripe:po_3, status:in_transit, method:standard, created:2026-01-28, trace:
assets:bank:checking 49.60 USD
assets:stripe -49.60 USD"
        )
    );
}
