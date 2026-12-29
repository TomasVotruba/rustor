<?php

declare(strict_types=1);

/*
 * Generates crates/rustor-types/src/nativefunction/returns.rs from the return types Rector adds.
 *
 * Usage: php scripts/generate_native_returns.php <rector-binary> <new-empty-dir> [<phpstan-function-map>]
 *
 * Writes one method per native function and argument kind to <new-empty-dir>, each returning a call of the function,
 * and runs Rector there. Keeps the functions Rector types the same for every kind. Run it on PHP 8.4, then rustfmt
 * formats the file. The functions of extensions this PHP lacks take their parameters from PHPStan's function map,
 * e.g. phar://vendor/phpstan/phpstan/phpstan.phar/resources/functionMap.php.
 */

if (($argc !== 3 && $argc !== 4) || ! is_dir($argv[2])) {
    fwrite(STDERR, "Usage: php scripts/generate_native_returns.php <rector-binary> <new-empty-dir> [<phpstan-function-map>]\n");
    exit(1);
}

// the type depends on the operands or on the docblock of the callback
const ARGUMENT_DEPENDENT = [
    'call_user_func', 'call_user_func_array', 'forward_static_call', 'forward_static_call_array', 'max', 'min',
];

// handled by the rules for bool, or not valid on every PHP 8 version
const SKIPPED_TYPES = ['', 'bool', 'null', 'true', 'false', '?false', 'never'];

[$rector, $directory] = [$argv[1], $argv[2]];
$tables = __DIR__ . '/../crates/rustor-types/src/nativefunction';

// the counts of required and of all non-variadic parameters, by function
$counts = [];
preg_match_all('~\(\s*"(\w+)",\s*&\[~', (string) file_get_contents($tables . '/parameters.rs'), $matches);
foreach ($matches[1] as $name) {
    if (function_exists($name) && (new ReflectionFunction($name))->isInternal()) {
        $reflection = new ReflectionFunction($name);
        $all = count(array_filter($reflection->getParameters(), static fn ($parameter) => ! $parameter->isVariadic()));
        $counts[$name] = [$reflection->getNumberOfRequiredParameters(), $all];
    }
}
if (isset($argv[3])) {
    $functionMap = require $argv[3];
    preg_match_all('~\(r"(\w+)", \d+\)~', (string) file_get_contents($tables . '/signatures.rs'), $matches);
    foreach ($matches[1] as $name) {
        if (isset($counts[$name]) || function_exists($name) || ! isset($functionMap[$name])) {
            continue;
        }
        $parameters = array_filter(
            array_keys($functionMap[$name]),
            static fn ($key): bool => is_string($key) && ! str_starts_with($key, '...')
        );
        $required = array_filter($parameters, static fn (string $key): bool => ! str_ends_with($key, '='));
        $counts[$name] = [count($required), count($parameters)];
    }
}
$functions = array_keys($counts);

// the functions return_type_of() and union_return_type_of() already know
$known = (string) file_get_contents($tables . '.rs');
$start = (int) strpos($known, 'fn return_type_of');
$unionEnd = (int) strpos($known, 'pub fn union_return_type');
preg_match_all('~"(\w+)"~', substr($known, $start, $unionEnd - $start), $matches);
$functions = array_diff($functions, $matches[1]);

// untyped, string, int and array required arguments, and every argument untyped
$kinds = ['Untyped' => '', 'String' => 'string ', 'Int' => 'int ', 'Array' => 'array ', 'All' => ''];
mkdir($directory . '/src');
foreach ($kinds as $kind => $type) {
    $methods = '';
    foreach ($functions as $name) {
        $count = $counts[$name][$kind === 'All' ? 1 : 0];
        $variables = array_map(static fn (int $i): string => '$p' . $i, $count > 0 ? range(0, $count - 1) : []);
        $parameters = implode(', ', array_map(static fn (string $variable): string => $type . $variable, $variables));
        $arguments = implode(', ', $variables);
        $methods .= "    public function f_{$name}({$parameters})\n    {\n        return {$name}({$arguments});\n    }\n\n";
    }
    file_put_contents("{$directory}/src/{$kind}.php", "<?php\n\nfinal class Probe{$kind}\n{\n{$methods}}\n");
}
file_put_contents($directory . '/rector.php', <<<'PHP'
<?php

return Rector\Config\RectorConfig::configure()
    ->withPaths([__DIR__ . '/src'])
    ->withPhpVersion(Rector\ValueObject\PhpVersion::PHP_84)
    ->withPreparedSets(typeDeclarations: true)
    ->withoutParallel();
PHP);

$command = sprintf('%s process --no-progress-bar --clear-cache --config %s', escapeshellarg((string) realpath($rector)), escapeshellarg($directory . '/rector.php'));
passthru(PHP_BINARY . ' -d memory_limit=-1 ' . $command, $exitCode);
if ($exitCode !== 0) {
    exit($exitCode);
}

$types = [];
foreach (array_keys($kinds) as $kind) {
    $code = (string) file_get_contents("{$directory}/src/{$kind}.php");
    preg_match_all('~function f_(\w+)\(.*?\)(?:: (\S+))?\n~', $code, $matches, PREG_SET_ORDER);
    foreach ($matches as $match) {
        $types[$match[1]][$match[2] ?? ''] = true;
    }
}
ksort($types, SORT_STRING);

$rows = '';
foreach ($types as $name => $found) {
    $type = (string) array_key_first($found);
    if (count($found) === 1 && ! in_array($type, SKIPPED_TYPES, true) && ! in_array($name, ARGUMENT_DEPENDENT, true)) {
        $prefix = str_contains($type, '\\') ? 'r' : '';
        $rows .= "    (\"{$name}\", {$prefix}\"{$type}\"),\n";
    }
}
file_put_contents($tables . '/returns.rs', <<<RUST
//! Generated by scripts/generate_native_returns.php from the return types Rector adds; do not edit.

/// The functions [`super::return_type`] and [`super::union_return_type`] leave out, lowercased and sorted, whose type
/// is the same for any arguments.
pub(super) const CALL_RETURNS: &[(&str, &str)] = &[
{$rows}];

RUST);
