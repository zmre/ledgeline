# Read an oracle manifest (fixtures/oracle/*/cases.toml) and print one
# tab-separated line per [[TABLE]] entry: the table name, then the values of
# the keys in `-v keys=a,b,c` (empty when absent).
#
# Understands only the flat subset the manifests are written in: `[[name]]`
# headers and one `key = "value"` or `key = ["a", "b"]` per line, no escapes.
# An array comes out as its items joined with single spaces.
#
#   awk -v table=case -v keys=name,csv,rules,expect -f scripts/oracle-manifest.awk cases.toml
function flush() {
    if (current == table) {
        line = current
        for (i = 1; i <= n; i++) line = line "\t" values[wanted[i]]
        print line
    }
    delete values
}
BEGIN { n = split(keys, wanted, ","); current = "" }
/^[[:space:]]*#/ || /^[[:space:]]*$/ { next }
/^\[\[[a-z]+\]\][[:space:]]*$/ {
    flush()
    current = $0
    gsub(/[][[:space:]]/, "", current)
    next
}
/^[a-z0-9_]+[[:space:]]*=/ {
    key = $0; sub(/[[:space:]]*=.*/, "", key)
    value = $0; sub(/^[^=]*=[[:space:]]*/, "", value)
    if (value ~ /^\[/) {
        gsub(/^\[|\][[:space:]]*$/, "", value)
        gsub(/"[[:space:]]*,[[:space:]]*"/, " ", value)
    }
    gsub(/^"|"[[:space:]]*$/, "", value)
    values[key] = value
    next
}
{ printf "%s:%d: not understood: %s\n", FILENAME, NR, $0 > "/dev/stderr"; failed = 1 }
END { flush(); if (failed) exit 1 }
