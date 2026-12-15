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

`scripts/compare_output.py` runs 44 rules, in 8 groups, with Rector and with rustor on laravel/framework and compares
the written files. It fails when any file differs, also in CI. Always use Rector `dev-main`, releases lag behind:

```bash
composer require --working-dir=<dir> rector/rector:dev-main
scripts/compare_output.py target/release/rustor <dir>/vendor/bin/rector <laravel-checkout>
```

A rule is listed only when it changes at least one file and no file differs. Of the 343 rules measured in the code
quality, coding style, dead code, type declaration and PHP version sets, 231 change nothing there with either tool. The
other 68 differ, mostly because:

- rustor writes an added class name short when it is imported, Rector fully qualified
- rustor adds no type to a method a subclass overrides or a trait declares, Rector does
- Rector reads types PHPStan infers, which rustor does not know
- Rector drops a comment or changes behavior
