// What is owed, the invoices, then one as the customer gets it.
await sleep(900);
go("/app/invoices");
const link = await until(() => document.querySelector('[data-testid="invoice-card"][data-number="1007"] [data-row-link]'));
await sleep(1100);
await tap(link);
const paper = await until(() => document.querySelector('[data-testid="invoice-paper"]'));
await sleep(900);
await bring(paper);
await sleep(1200);
