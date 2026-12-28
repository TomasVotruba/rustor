<?php

declare(strict_types=1);

/*
 * Generates crates/rustor-types/src/nativefunction/methods.rs from the return types Rector adds.
 *
 * Usage: php scripts/generate_native_methods.php <rector-binary> <new-empty-dir>
 *
 * Writes one method per public method of every built-in class and interface to <new-empty-dir>, each returning a
 * call of it, once with the required arguments and once with all of them, and runs Rector there. Keeps the methods
 * Rector types the same both times and whose signature PHPStan does not vary by PHP version, as PHPStan reads the
 * signatures of the PHP it runs on. Run it on PHP 8.4 with the bundled extensions, then rustfmt formats the file.
 */

if ($argc !== 3 || ! is_dir($argv[2])) {
    fwrite(STDERR, "Usage: php scripts/generate_native_methods.php <rector-binary> <new-empty-dir>\n");
    exit(1);
}

// extensions PHP does not bundle
const SKIPPED_EXTENSIONS = ['imap', 'mailparse', 'mongodb', 'pcov', 'rdkafka', 'xdebug'];

// extensions PHP does not bundle, read from the stubs PHPStan ships
const STUBBED_EXTENSIONS = [
    'memcached' => ['memcached/memcached.stub'],
    'redis' => ['redis/Redis.stub', 'redis/RedisArray.stub', 'redis/RedisCluster.stub', 'redis/RedisSentinel.stub'],
];

// left to the rules for void and never, or no type at all
const SKIPPED_TYPES = ['', 'void', 'never', 'null'];

[, $rector, $directory] = $argv;

$phar = null;
for ($dir = dirname((string) realpath($rector)); $phar === null && $dir !== dirname($dir); $dir = dirname($dir)) {
    foreach (["{$dir}/phpstan/phpstan/phpstan.phar", "{$dir}/vendor/phpstan/phpstan/phpstan.phar"] as $candidate) {
        if (is_file($candidate)) {
            $phar = 'phar://' . $candidate;
            break;
        }
    }
}
if ($phar === null) {
    fwrite(STDERR, "PHPStan not found next to Rector\n");
    exit(1);
}
$classes = [];
foreach (array_merge(get_declared_classes(), get_declared_interfaces()) as $name) {
    $class = new ReflectionClass($name);
    if (! $class->isInternal() || in_array(strtolower((string) $class->getExtensionName()), SKIPPED_EXTENSIONS, true)) {
        continue;
    }
    $classes[] = $class;
}
// the classes of the extensions PHP does not bundle that PHPStan knows from its stubs, when not loaded
foreach (STUBBED_EXTENSIONS as $extension => $files) {
    if (extension_loaded($extension)) {
        continue;
    }
    $declared = array_merge(get_declared_classes(), get_declared_interfaces());
    foreach ($files as $file) {
        require "{$phar}/vendor/jetbrains/phpstorm-stubs/{$file}";
    }
    foreach (array_diff(array_merge(get_declared_classes(), get_declared_interfaces()), $declared) as $name) {
        $classes[] = new ReflectionClass($name);
    }
}

$kinds = ['Required' => false, 'All' => true];
mkdir($directory . '/src');
foreach ($kinds as $kind => $all) {
    $methods = '';
    foreach ($classes as $index => $class) {
        foreach ($class->getMethods(ReflectionMethod::IS_PUBLIC) as $method) {
            if ($method->isConstructor() || $method->isDestructor() || str_starts_with($method->getName(), '__')) {
                continue;
            }
            $count = $all
                ? count(array_filter($method->getParameters(), static fn ($parameter) => ! $parameter->isVariadic()))
                : $method->getNumberOfRequiredParameters();
            $arguments = implode(', ', array_map(static fn (int $i): string => '$p' . $i, $count > 0 ? range(0, $count - 1) : []));
            $parameters = $count > 0 ? ', ' . $arguments : '';
            $call = $method->isStatic()
                ? '\\' . $class->getName() . '::' . $method->getName() . "({$arguments})"
                : '$o->' . $method->getName() . "({$arguments})";
            $probe = 'm_' . $index . '_' . $method->getName();
            $methods .= "    public function {$probe}(\\{$class->getName()} \$o{$parameters})\n    {\n        return {$call};\n    }\n\n";
        }
    }
    file_put_contents("{$directory}/src/{$kind}.php", "<?php\n\nfinal class Probe{$kind}\n{\n{$methods}}\n");
}
// the methods whose signature PHPStan varies by PHP version, from its function map deltas and versioned stubs
$versioned = [];
foreach (['81', '82', '83', '84', '85', '86'] as $version) {
    $delta = require "{$phar}/resources/functionMap_php{$version}delta.php";
    foreach (array_merge(array_keys($delta['new'] ?? []), array_keys($delta['old'] ?? [])) as $name) {
        $versioned[strtolower(explode("'", $name)[0])] = true;
    }
}
$stubs = new RecursiveIteratorIterator(new RecursiveDirectoryIterator("{$phar}/vendor/phpstan/php-8-stubs/stubs"));
foreach ($stubs as $stub) {
    $code = (string) file_get_contents($stub->getPathname());
    if (! preg_match('~^(?:final |abstract )*(?:class|interface|enum) (\w+)~m', $code, $class)) {
        continue;
    }
    $namespace = preg_match('~^namespace ([\w\\\\]+);~m', $code, $match) ? $match[1] . '\\' : '';
    // a method added by a version keeps its one signature, unlike one declared once per version
    preg_match_all('~((?:#\[[^\]]*\]\s*)*)(?:public |static |final |abstract )*function (\w+)~', $code, $matches, PREG_SET_ORDER);
    $declarations = array_count_values(array_map(static fn (array $match): string => strtolower($match[2]), $matches));
    foreach ($matches as [, $attributes, $method]) {
        if (str_contains($attributes, '\\Until(') || $declarations[strtolower($method)] > 1) {
            $versioned[strtolower($namespace . $class[1] . '::' . $method)] = true;
        }
    }
}

$types = [];
file_put_contents($directory . '/rector.php', <<<'PHP'
<?php

return Rector\Config\RectorConfig::configure()
    ->withPaths([__DIR__ . '/src'])
    ->withPhpVersion(Rector\ValueObject\PhpVersion::PHP_84)
    ->withPreparedSets(typeDeclarations: true)
    ->withoutParallel();
PHP);
$command = sprintf('%s process --no-progress-bar --clear-cache --dry-run --output-format=json --config %s', escapeshellarg((string) realpath($rector)), escapeshellarg($directory . '/rector.php'));
exec(PHP_BINARY . ' -d memory_limit=-1 ' . $command, $output, $exitCode);
if ($exitCode !== 0 && $exitCode !== 2) {
    exit($exitCode);
}
$diffs = json_decode(implode("\n", $output), true, flags: JSON_THROW_ON_ERROR)['file_diffs'] ?? [];

$typed = [];
foreach ($diffs as $diff) {
    preg_match_all('~^\+    public function m_(\d+)_(\w+)\(.*?\): (\S+)$~m', $diff['diff'], $matches, PREG_SET_ORDER);
    foreach ($matches as $match) {
        $typed[basename((string) $diff['file'], '.php')][$match[1] . '_' . $match[2]] = $match[3];
    }
}
foreach (array_keys($kinds) as $kind) {
    $code = (string) file_get_contents("{$directory}/src/{$kind}.php");
    preg_match_all('~function m_(\d+)_(\w+)\(~', $code, $matches, PREG_SET_ORDER);
    foreach ($matches as $match) {
        $key = strtolower($classes[(int) $match[1]]->getName()) . '::' . strtolower($match[2]);
        $types[$key][$typed[$kind][$match[1] . '_' . $match[2]] ?? ''] = true;
    }
}
ksort($types, SORT_STRING);

$rows = '';
foreach ($types as $key => $found) {
    $type = (string) array_key_first($found);
    if (count($found) === 1 && ! in_array($type, SKIPPED_TYPES, true) && ! isset($versioned[$key])) {
        [$class, $method] = explode('::', $key);
        $prefix = str_contains($type . $class, '\\') ? 'r' : '';
        $rows .= "    ({$prefix}\"{$class}\", \"{$method}\", {$prefix}\"{$type}\"),\n";
    }
}
file_put_contents(__DIR__ . '/../crates/rustor-types/src/nativefunction/methods.rs', <<<RUST
//! Generated by scripts/generate_native_methods.php from the return types Rector adds; do not edit.

/// The return type of each public method of a built-in class or interface, by lowercased class and method name,
/// sorted, whose type is the same for any arguments.
pub(super) const METHOD_RETURNS: &[(&str, &str, &str)] = &[
{$rows}];

RUST);
