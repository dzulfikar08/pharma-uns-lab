| from \ to | dcs-sim | ems-sim | edge | site-broker | bridge | dmz-broker | historian | db |
|---|---|---|---|---|---|---|---|---|
| dcs-sim | — | 5020 | · | · | · | · | · | · |
| ems-sim | 4840 | — | · | · | · | · | · | · |
| edge | 4840 | 5020 | — | 8883 | · | · | · | · |
| site-broker | · | · | · | — | · | · | · | · |
| bridge | · | · | · | 8883 | — | 8883 | · | · |
| dmz-broker | · | · | · | · | · | — | · | · |
| historian | · | · | · | · | · | 8883 | — | 5432 |
| db | · | · | · | · | · | · | · | — |

Open TCP ports from each container (rows) to each container (columns), any of its addresses; · none.
