# Group journal lines (`[repli]`)

Bridge stdout lines about ground and air groups, read by the audit (`audit_repli` in `wafl-reporting`).
Common prefix: `[repli] t=<game seconds> <nick> groupe [aérien ]<name> ...`.

`<name>` is the zone name of the group's heaviest zone (`NE`, `CHASSE-C`). It changes when the group
drifts and is reused by unrelated groups, so **never join lines on `<nick>` + `<name>`**: use the `uid`.

## Stable id (`uid`)

- `uid=G<n>` ground, `uid=A<n>` air, `n` increasing per army and kind, never reused.
- A group keeps its uid while, at the next reading, it is the closest group of the same role within
  1.5 × merge distance of a group known at the previous reading (one-to-one, closest pairs first).
  A rename (other heaviest zone) keeps the uid and writes no line.
- A group that no longer matches vanishes (`disparu`); a group that matches nothing is new (`formé`),
  even if it reuses a vanished group's name.
- A group below the minimum size does not exist (it counts as vanished).

## Lines

| Line | Tail after the existing text |
|---|---|
| `... formé : <n> unités (<x>, <z>)` | ` uid=<uid>`, then ` from=<uid>,<uid>` if vanished groups of this reading name it as their successor |
| `... fusion : <n> unités (<x>, <z>), <k> unités absorbées` | ` uid=<uid>` (first reading where small groups are absorbed) |
| `... disparu : <n> unités (<x>, <z>), successeur <name>` or `, sans successeur` | ` uid=<uid>`, then ` succ=<uid>` when there is a successor (same role within 1.5 × merge distance, e.g. merged into it) |
| `... <name> en déficit : ...` / `sorti du déficit` / `: fin (<raison>)` / `: repli (<via>), ...` | ` uid=<uid>` (`?` if the name is not tracked) |

`uid=`, `succ=` and `from=` are `key=value` suffixes (last tokens of the line), absent in logs before this
change. Audit XML (`evenement`): optional attributes `uid`, `succ`, `from` (XSD 1.1).

Lineage reads from either side: a vanished group says `succ`, the group that took over says `from`.
Retreat levers still carry the group name (`groupe`); tie a lever to its uid with the `[repli] ... repli` line of the same reading.
