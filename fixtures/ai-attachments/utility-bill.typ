#set page(width: 8.5in, height: 11in, margin: 0.8in)
#set text(size: 10pt)
#text(size: 16pt, weight: "bold")[Front Range Power & Water] \
Account 0099-1234 #h(1fr) Statement date 2026-02-03 \
Service period 2026-01-01 to 2026-01-31
#v(12pt)
#table(
  columns: (3fr, 1fr, 1fr, 1fr),
  stroke: none,
  align: (left, right, right, right),
  [*Description*], [*Usage*], [*Rate*], [*Amount*],
  [Electricity energy charge], [612 kWh], [\$0.1180], [\$72.22],
  [Electricity delivery], [612 kWh], [\$0.0410], [\$25.09],
  [Water usage], [4,200 gal], [\$0.0062], [\$26.04],
  [Wastewater service], [], [], [\$31.50],
)
#v(8pt)
#align(right)[Total amount due: *\$154.85* by 2026-02-24]
