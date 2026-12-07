# Parity with reco

Rules of reco (`rector/rule/`) and whether rustor has a port.

| Set | reco | ported | todo | % |
|---|---:|---:|---:|---:|
| core | 355 | 355 | 0 | 100 |
| types | 83 | 83 | 0 | 100 |
| phpunit | 109 | 109 | 0 | 100 |
| symfony | 144 | 144 | 0 | 100 |
| doctrine | 83 | 83 | 0 | 100 |
| downgrade | 97 | 97 | 0 | 100 |
| pest | 5 | 5 | 0 | 100 |
| **all** | 876 | 876 | 0 | 100 |

## Sets

22 of reco's 29 sets exist in rustor. Rules of a missing set still run with `--rule`.
The `rector-<set>` mirrors of Rector's own sets are not ported either.

Missing: `carbon`, `code-quality`, `coding-style`, `early-return`, `enum-migration`, `psr-12`, `solid`.
