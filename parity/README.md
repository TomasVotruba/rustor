# What is left to match Rector

The benchmark of the main [README](../README.md#speed), run again on laravel/framework `src/` (1761 files, commit
`344efc0`) with rustor `b79a60e` and Rector dev-main `a6b8f3f`, both with the `rector.php` below. Rector runs with the
project's autoloader and without its own test stubs, see [Reproduce](#reproduce).

| | Files |
|---|---:|
| changed by Rector | 1084 |
| changed by rustor | 1065 |
| same output as Rector | 708 |
| **[different](different): changed by both, not the same way** | **356** |
| **[rector-only](rector-only): changed by Rector only, see [below](#changed-by-rector-only)** | **20** |
| **[rustor-only](rustor-only): changed by rustor only** | **1** |

Each `.diff` turns what rustor writes into what Rector writes: `-` is rustor, `+` is Rector.

## Changed by both or by rustor only

A file with several differences counts for each. "Only this" counts the files that match once it is fixed.

| Difference | Places | Files | Only this | |
|---|---:|---:|---:|---|
| return type missing | 392 | 223 | 177 | Rector adds a return type, rustor none: mostly types PHPStan infers |
| return type not in Rector | 15 | 12 | 5 | rustor adds a return type Rector does not, 1 of them Rector adds when run 3 more times |
| other return type | 29 | 21 | 13 | both add a type, not the same one, e.g. `true` and `bool` |
| parameters | 144 | 83 | 43 | a parameter type, or a promoted property, differs |
| docblock or body only | - | 71 | 71 | signatures are equal |

## Changed by Rector only

The diffs name the Rector rules behind them on the first line. A file is listed once, under its main cause.

| Cause | Files | Why rustor skips it |
|---|---:|---|
| inferred type | 13 | The type comes from PHPStan inference: `apcu_*()`, `preg_match()`, `new $class`, static properties, call chains, e.g. [Container/Util](rector-only/Container/Util.php.diff) |
| vendor class | 5 | The type comes from a class of `vendor/`: the `SUCCESS` and `FAILURE` constants of Symfony's `Command`, e.g. [UpCommand](rector-only/Foundation/Console/UpCommand.php.diff), and `Carbon` in [InteractsWithTime](rector-only/Support/InteractsWithTime.php.diff) |
| class hierarchy | 2 | A subclass below a class using the trait overrides the methods ([HasParameters](rector-only/Console/Concerns/HasParameters.php.diff)), or a parent class might already be `\Stringable` ([Type](rector-only/JsonSchema/Types/Type.php.diff)) |

### Rules

A file changed by several rules counts for each. `RemoveUselessReturnTagRector` mostly follows another rule: the tag is
useless only once the type is added.

| Rector rule | Files |
|---|---:|
| RemoveUselessReturnTagRector | 10 |
| ReturnTypeFromStrictConstantReturnRector | 4 |
| AddArrowFunctionReturnTypeRector | 3 |
| ReturnTypeFromStrictTypedCallRector | 3 |
| ReturnUnionTypeRector | 3 |
| ReturnTypeFromStrictNativeCallRector | 2 |
| BoolReturnTypeFromBooleanStrictReturnsRector | 1 |
| NumericReturnTypeFromStrictReturnsRector | 1 |
| RemoveAlwaysTrueIfConditionRector | 1 |
| RemoveUnreachableStatementRector | 1 |
| RemoveUselessUnionReturnDocblockRector | 1 |
| ReturnTypeFromReturnDirectArrayRector | 1 |
| ReturnTypeFromReturnNewRector | 1 |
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
