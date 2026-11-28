# Assistant attachment fixtures (plan 49 WP9)

Invented documents only: no real invoices, receipts or emails. The PDFs and
the PNG are built from the `.typ` sources with typst:

    nix run nixpkgs#typst -- compile apple-invoice.typ apple-invoice.pdf
    nix run nixpkgs#typst -- compile --format png --ppi 110 restaurant-receipt.typ scanned-receipt.png

`amazon-order.eml` is hand-written: an HTML part with the order as a table,
and a plain-text part that flattens it (the failure plan 49 §8.1 guards
against: items and prices in separate runs).
