# Turn `hledger balance --flat -O csv` (mixed amounts joined by ", " in one
# cell) into one "account","amount" row per commodity.
NR == 1 { print; next }
{
  match($0, /^"[^"]*",/); acct = substr($0, 1, RLENGTH - 1)
  rest = substr($0, RLENGTH + 2); sub(/"$/, "", rest)
  n = split(rest, parts, ", ")
  for (i = 1; i <= n; i++) printf "%s,\"%s\"\n", acct, parts[i]
}
