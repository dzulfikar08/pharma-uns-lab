| from \ to | dcs-sim | ems-sim | edge | broker | historian | db |
|---|---|---|---|---|---|---|
| dcs-sim | — | 5020 | · | · | · | · |
| ems-sim | 4840 | — | · | · | · | · |
| edge | 4840 | 5020 | — | 1883, 9010 | · | 5432 |
| broker | · | · | · | — | · | 5432 |
| historian | · | · | · | 1883, 9010 | — | 5432 |
| db | · | · | · | 1883, 9010 | · | — |

Open TCP ports from each container (rows) to each container (columns), any of its addresses; · none.
