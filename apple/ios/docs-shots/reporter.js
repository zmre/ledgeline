// A run logged on its card; the dashboard has it.
const card = await until(() => document.querySelector('[data-testid="tracker-card"][data-account="fitness:run"]'));
await bring(card, "center");
const field = card.querySelector('[data-testid="tracker-value"]');
press(...middle(field));
await sleep(260);
lift();
for (const typed of ["4", "4.", "4.5"]) {
    field.value = typed;
    field.dispatchEvent(new Event("input", {bubbles: true}));
    await sleep(170);
}
await sleep(300);
await tap([...card.querySelectorAll("button")].find((button) => button.textContent.trim() === "Log"));
await sleep(1600);
go("/app/?tab=reports&report=reports%2Ffitness.md");
await sleep(2600);
