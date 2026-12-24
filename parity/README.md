# What is left to match Rector

The benchmark of the main [README](../README.md#speed), run again on laravel/framework `src/` (1761 files, commit
`344efc0`) with rustor `b0084bb5` and Rector dev-main `8196b63`, both with the `rector.php` below. Rector runs with the
project's autoloader and without its own test stubs, see [Reproduce](#reproduce).

| | Files |
|---|---:|
| changed by Rector | 1085 |
| changed by rustor | 1068 |
| same output as Rector | 729 |
| **[different](different): changed by both, not the same way** | **338** |
| **[rector-only](rector-only): changed by Rector only, see [below](#changed-by-rector-only)** | **18** |
| **[rustor-only](rustor-only): changed by rustor only** | **1** |

Each `.diff` turns what rustor writes into what Rector writes: `-` is rustor, `+` is Rector.

Rector's numbers move from run to run: its parallel workers read files that other workers already changed, so a type taken
from another method is there in one run and not in the next. A second run changed 1083 files, with 342 return types
missing, 29 other and 143 parameters.

## Changed by both or by rustor only

A file with several differences counts for each. "Only this" counts the files that match once it is fixed.

| Difference | Places | Files | Only this | |
|---|---:|---:|---:|---|
| return type missing | 360 | 204 | 158 | Rector adds a return type, rustor none: mostly types PHPStan infers, 46 of them rustor adds when run again |
| return type not in Rector | 15 | 12 | 6 | rustor adds a return type Rector does not, 2 of them Rector adds when run 3 more times |
| other return type | 20 | 17 | 10 | both add a type, not the same one, e.g. `true` and `bool` |
| parameters | 148 | 83 | 42 | a parameter type, or a promoted property, differs |
| docblock or body only | - | 75 | 75 | signatures are equal |

## Changed by Rector only

The diffs name the Rector rules behind them on the first line. A file is listed once, under its main cause.

| Cause | Files | Why rustor skips it |
|---|---:|---|
| inferred type | 12 | The type comes from PHPStan inference: `apcu_*()`, `preg_match()`, `new $class`, static properties, `is_array()` checks, e.g. [Container/Util](rector-only/Container/Util.php.diff) |
| run order | 3 | The type comes from a method Rector typed earlier in the same run, e.g. [QueryExecuted](rector-only/Database/Events/QueryExecuted.php.diff): not in every Rector run |
| vendor class | 1 | The type comes from a class of `vendor/`: `Carbon` in [InteractsWithTime](rector-only/Support/InteractsWithTime.php.diff) |
| class hierarchy | 2 | A subclass below a class using the trait overrides the methods ([HasParameters](rector-only/Console/Concerns/HasParameters.php.diff)), or a parent class might already be `\Stringable` ([Type](rector-only/JsonSchema/Types/Type.php.diff)) |

### Rules

A file changed by several rules counts for each. `RemoveUselessReturnTagRector` mostly follows another rule: the tag is
useless only once the type is added.

| Rector rule | Files |
|---|---:|
| RemoveUselessReturnTagRector | 9 |
| ReturnTypeFromStrictTypedCallRector | 4 |
| ReturnUnionTypeRector | 3 |
| AddArrowFunctionReturnTypeRector | 2 |
| ReturnTypeFromStrictNativeCallRector | 2 |
| BoolReturnTypeFromBooleanStrictReturnsRector | 1 |
| NumericReturnTypeFromStrictReturnsRector | 1 |
| RemoveAlwaysTrueIfConditionRector | 1 |
| RemoveUnreachableStatementRector | 1 |
| RemoveUselessParamTagRector | 1 |
| RemoveUselessUnionReturnDocblockRector | 1 |
| ReturnTypeFromReturnDirectArrayRector | 1 |
| ReturnTypeFromReturnNewRector | 1 |
| ReturnTypeFromStrictNewArrayRector | 1 |
| ReturnTypeFromStrictParamRector | 1 |
| StrictArrayParamDimFetchRector | 1 |
| StringableForToStringRector | 1 |

## Reproduce

Four git copies of laravel/framework at `344efc0`, each after `composer install` and with this `rector.php`:

```php
return RectorConfig::configure()
    ->withPaths([__DIR__ . '/src'])
    ->withPhpSets()
    ->withPreparedSets(deadCode: true, typeDeclarations: true);
```

Rector from a rector-src clone needs two fixes, or it misses the classes of `vendor/` or reads fakes of them:

- `--autoload-file vendor/autoload.php`: Laravel's `vendor/` holds `rector/rector`, so `bin/rector` does not load the
  project's autoloader by itself.
- The `autoload-dev` classmap of rector-src holds `stubs/`: fake Symfony, Illuminate and other classes for its tests,
  that shadow the real ones. Drop them, in a copy of the clone, with `grep -v "'/stubs/"` on
  `vendor/composer/autoload_classmap.php` and `vendor/composer/autoload_static.php`.

```bash
# in the "rector" copy; in the "rector-later" copy, holding the result, 3 more times
php ../rector-src/bin/rector process --autoload-file vendor/autoload.php --no-progress-bar --output-format=json > ../rector.json

# in the "rustor" copy
rustor run

scripts/parity.py laravel rector rustor rector-later --json rector.json --write parity
```
