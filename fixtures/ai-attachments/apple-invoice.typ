#set page(width: 8.5in, height: 11in, margin: 0.8in)
#set text(font: "New Computer Modern", size: 10pt)
#text(size: 18pt, weight: "bold")[Apple] #h(1fr) INVOICE
#v(8pt)
Order ID: MX4Q2Z7K #h(1fr) Invoice date: 2026-03-14 \
Billed to: Visa ending 4242
#v(14pt)
#table(
  columns: (3fr, 1.4fr, 1fr),
  stroke: none,
  align: (left, left, right),
  [*Item*], [*Type*], [*Price*],
  [iCloud+ with 200 GB (Monthly)], [Subscription], [\$2.99],
  [Things 3], [App], [\$9.99],
  [Arrival (HD)], [Movie], [\$14.99],
)
#v(10pt)
#align(right)[
  #table(columns: (auto, 6em), stroke: none, align: (left, right),
    [Subtotal], [\$27.97], [Tax], [\$2.24], [*Total*], [*\$30.21*])
]
