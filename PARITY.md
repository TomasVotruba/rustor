# Parity with reco

Rules of reco (`rector/rule/`) and whether rustor has a port.

| Set | reco | ported | todo | % |
|---|---:|---:|---:|---:|
| core | 356 | 356 | 0 | 100 |
| types | 84 | 83 | 1 | 98 |
| phpunit | 109 | 109 | 0 | 100 |
| symfony | 144 | 143 | 1 | 99 |
| doctrine | 83 | 83 | 0 | 100 |
| downgrade | 97 | 96 | 1 | 98 |
| pest | 5 | 5 | 0 | 100 |
| **all** | 878 | 875 | 3 | 99 |

## Todo: types (1)

- add-mock-object-property-type

## Todo: symfony (1)

- service-setters-to-setters-autodiscovery

## Todo: downgrade (1)

- downgrade-dereferenceable-operation

## Sets

20 of reco's 29 sets exist in rustor. Rules of a missing set still run with `--rule`.
The `rector-<set>` mirrors of Rector's own sets are not ported either.

Missing: `carbon`, `code-quality`, `coding-style`, `early-return`, `enum-migration`, `php`, `psr-12`, `solid`, `types`.
