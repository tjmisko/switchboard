# Federation stream format

A remote host relays snapshots of its live view as JSON lines over ssh. It does
not relay the hook datagrams, and the lines are not a binary frame.

## Why snapshots

The hub cannot rebuild a remote board from datagrams. Process detection,
placement, focus and transcript state are read on the host itself, several
event kinds have no wire encoding, and a dropped datagram is never corrected.
A snapshot replaces everything the hub knows about that host, so a lost line
costs nothing: the next one resyncs.

## Why JSON

Measured on one host over 21.5 hours:

| Relay | Unit | Count | Per day |
|---|---|---|---|
| Hook datagrams | about 135 B | 16,213 | about 2.2 MB |
| JSON snapshots | about 2.6 KB at 4 sessions | 824 | about 2.2 MB |
| Binary snapshots | about 207 B a row against 590 | 824 | about 0.9 MB |

A binary frame would save about 65% a row, about 1.3 MB a day per host. That
does not pay for a second encoding, and it would lose
`ssh host switchboard stream | jq`.

## When to revisit

If the number of hosts, or the rows per host, grows tenfold.
