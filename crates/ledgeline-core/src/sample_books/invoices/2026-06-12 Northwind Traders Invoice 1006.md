---
title: 2026-06-12 Northwind Traders Invoice 1006
type: invoice
template: /invoices/tpl/classic.html
status: sent
invoice_num: 1006
date: 2026-06-12
terms: 30
due_date: 2026-07-12
reference: PO 4471
customer: "[[Northwind Traders]]"
invoicee_name: Northwind Traders
invoicee_email: ap@northwind.example
invoicee_address: |
  2200 Harbor Way, Suite 300
  Portland, OR 97209
invoicer: "[[Juniper Studio]]"
invoicer_name: Juniper Studio
invoicer_email: hello@juniperstudio.example
invoicer_phone: +1 (541) 555-0127
invoicer_address: |
  88 Alder Street
  Eugene, OR 97401
sent_date: 2026-06-12
sent_via: portal
paid: partial 2026-06-27 $2,000
---

The online shop is delivered. This is the balance, less your deposit.

| Code | Description                   | Qty | Unit | Rate          | Amount        | *Account*                     |
|:-----|:------------------------------|----:|:-----|--------------:|--------------:|:------------------------------|
|      | Online shop: design and build |     |      |               | $6,000.00     | income:consulting             |
| DEV  | Design and development        | 6   | h    | $95           | $570.00       | income:consulting             |
|      | Less deposit (Invoice 1002)   |     |      |               | -$3,000.00    | liabilities:customer-deposits |
|      |                               |     |      | **Total due** | **$3,570.00** |                               |

## Payment

Please pay by bank transfer to Juniper Studio, account 000123456, routing 000987654, quoting the invoice number. Thank you!
