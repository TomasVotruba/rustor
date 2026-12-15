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

rustor has exactly Rector's sets, with the same rules: 53 sets of rector-src, rector-phpunit, rector-symfony,
rector-doctrine, rector-downgrade-php and rector-pest. Configured rules and imported sets are left out.
CI checks it with `scripts/compare_sets.py`. Rules in no Rector set still run with `--rule`.

## Output

`scripts/compare_output.py` runs a few rules alone with Rector and with rustor on laravel/framework and compares the
written files. It fails when any file differs. Always use Rector `dev-main`, releases lag behind:

```bash
composer require --working-dir=<dir> rector/rector:dev-main
scripts/compare_output.py target/release/rustor <dir>/vendor/bin/rector <laravel-checkout>
```
