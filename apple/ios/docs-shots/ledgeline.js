// The transactions, a card swiped open, then Holdings.
const card = await until(() => document.querySelectorAll("[data-txn]")[2]);
await bring(card.parentElement);
await sleep(700);
await swipe(document.querySelectorAll("[data-txn]")[4], -170);
await sleep(1500);
go("/holdings");
await until(() => document.querySelector('[data-testid="holdings-insights"]'));
await sleep(1500);
