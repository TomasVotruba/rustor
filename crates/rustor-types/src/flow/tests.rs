use php_parser::ast::Node;

use super::TypeMap;
use crate::classsignature::Collector;
use crate::nodewalk::inspect;
use crate::testing::with_root;

/// The type of each returned expression in source order, `-` for one the pass does not prove.
fn returned(source: &str) -> Vec<String> {
    with_root(&format!("<?php\n{source}"), |_, root| {
        let mut signatures = Collector::new();
        signatures.collect(root);
        let types = TypeMap::of(root, Some(&signatures));
        let mut found = Vec::new();
        inspect(root, &mut |node| {
            if let Node::StmtReturn(statement) = node
                && let Some(expr) = &statement.expr
            {
                found.push(
                    types
                        .get(expr)
                        .map_or("-".to_string(), |known| known.members().join("|")),
                );
            }
            true
        });
        found
    })
}

#[test]
fn reads_the_last_write() {
    assert_eq!(
        returned("function run() { $value = 1; $value = 'one'; return $value; }"),
        ["string"]
    );
}

#[test]
fn reads_a_value_of_any_type_a_check_proves_falsy() {
    assert_eq!(
        returned(
            "function run($value, ?int $count) { if ($value) { throw new \\Exception(); } if ($count) { return $value; } return $count; }"
        ),
        ["false|int|float|string|array|null", "int|null"]
    );
}

#[test]
fn types_a_long_concat_chain() {
    let chain = " . $value . 'a'".repeat(1500);
    let code = format!("function run(int $value) {{ return 'a'{chain}; }}");
    // the parser and the other walks recurse, the binary runs them on a large stack too
    let types = std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(move || returned(&code))
        .expect("thread starts")
        .join()
        .expect("thread ends");
    assert_eq!(types, ["string"]);
}

#[test]
fn reads_base64_decode_by_its_native_signature() {
    assert_eq!(
        returned(
            "function run(string $key, $flag) { if ($flag) { $key = base64_decode(substr($key, 7)); } return $key; }"
        ),
        ["string|false"]
    );
    assert_eq!(
        returned("function run() { $key = base64_decode('a2V5', true); return $key; }"),
        ["-"]
    );
}

#[test]
fn joins_branches() {
    assert_eq!(
        returned("function run($flag) { if ($flag) { $value = 1; } else { $value = 'one'; } return $value; }"),
        ["string|int"]
    );
}

#[test]
fn skips_a_path_leaving_a_variable_undefined() {
    let cases = [
        ("if ($flag) { $value = 1; } return $value;", "int"),
        ("foreach ($flag as $item) { $value = 'x'; } return $value;", "string"),
        ("$value = 1; if ($flag) { unset($value); } return $value;", "int"),
        (
            "if ($flag) { $value = 'x'; } if (! isset($value)) { $value = 1; } return $value;",
            "string|int",
        ),
        ("return $value;", "-"),
        ("$value = 1; unset($value); return $value;", "-"),
    ];
    for (body, expected) in cases {
        let source = format!("function run($flag) {{ {body} }}");
        assert_eq!(returned(&source), [expected], "{body}");
    }
}

#[test]
fn tells_a_variable_some_path_leaves_undefined() {
    let cases = [
        ("if ($flag) { $value = 1; } return $value;", false),
        ("foreach ($flag as $item) { $value = 1; } return $value;", false),
        ("try { run(); $value = 1; } catch (Error $e) {} return $value;", false),
        ("$value = 1; if ($flag) { unset($value); } return $value;", false),
        (
            "$value = 1; try { unset($value); run(); $value = 2; } catch (Error $e) {} return $value;",
            false,
        ),
        (
            "if ($flag) { $value = 1; } return function () use ($value) { return $value; };",
            false,
        ),
        ("if ($flag) { $value = 1; } return fn () => $value;", true),
        ("if ($flag) { $value = 1; } else { $value = 2; } return $value;", true),
        ("if ($flag) { $value = 1; } $value = 2; return $value;", true),
        ("if ($flag) { $value = 1; } if (isset($value)) { return $value; }", true),
        ("foreach ($flag as $item) { $value = 1; return $value; }", true),
        ("return $flag;", true),
    ];
    for (body, expected) in cases {
        let source = format!("<?php function run(array $flag) {{ {body} }}");
        let defined = with_root(&source, |_, root| {
            let types = TypeMap::of(root, None);
            let mut defined = true;
            inspect(root, &mut |node| {
                if let Node::StmtReturn(statement) = node
                    && let Some(expr) = &statement.expr
                {
                    defined &= types.get(expr).is_some() && types.get_defined(expr).is_some();
                }
                true
            });
            defined
        });
        assert_eq!(defined, expected, "{body}");
    }
}

#[test]
fn leaves_out_a_variable_one_branch_leaves_unknown() {
    let cases = [
        "function run($value, $flag) { if ($flag) { $value = 1; } return $value; }",
        "function run($flag) { $value = other(); if ($flag) { $value = 1; } return $value; }",
        "function run($flag) { preg_match('/a/', $flag, $value); if ($flag) { $value = 1; } return $value; }",
        "function run($flag) { foreach ($flag as $value) {} if ($flag) { $value = 1; } return $value; }",
        "function run($flag) { if ($flag) { [$value] = $flag; } else { $value = 1; } return $value; }",
        "function run($flag) { if ($flag) { $_GET = 1; } return $_GET; }",
        "$run = function () use ($value) { if (rand()) { $value = 1; } return $value; };",
    ];
    for source in cases {
        assert_eq!(returned(source), ["-"], "{source}");
    }
}

#[test]
fn leaves_out_a_concatenated_array() {
    assert_eq!(
        returned("function run(array $items) { $text = $items . 'x'; return $text; }"),
        ["-"]
    );
    assert_eq!(
        returned("function run(array $items) { $text = $items . 'x' . 'y'; return $text; }"),
        ["-"]
    );
    assert_eq!(
        returned("function run(array $items) { $items .= 'x'; return $items; }"),
        ["-"]
    );
    assert_eq!(
        returned("function run($value) { $value .= 'x'; return $value; }"),
        ["string"]
    );
}

#[test]
fn drops_a_branch_that_ends() {
    assert_eq!(
        returned("function run(?string $value) { if ($value === null) { throw new \\Exception(); } return $value; }"),
        ["string"]
    );
    assert_eq!(
        returned("function run(?string $value) { $value ?? throw new \\Exception(); return $value; }"),
        ["string"]
    );
}

#[test]
fn narrows_checks() {
    assert_eq!(
        returned("function run($value) { if (is_string($value) || is_int($value)) { return $value; } return $value; }"),
        ["string|int", "-"]
    );
    assert_eq!(
        returned(
            "function run(int|string|null $value) { if (! is_int($value) && $value) { return $value; } return 1; }"
        ),
        ["string", "int"]
    );
    assert_eq!(
        returned("class A {} function run($value) { return $value instanceof A ? $value : null; }"),
        ["\\A|null"]
    );
}

#[test]
fn narrows_a_compared_literal() {
    assert_eq!(
        returned(
            "function run(string|int|null $value) { if ($value === 'a' || $value === null) { return 1.5; } return $value; }"
        ),
        ["float", "string|int"]
    );
}

#[test]
fn narrows_an_assignment_in_a_condition() {
    assert_eq!(
        returned(
            "class A { public function find(): ?A { return null; } }
            function run(A $a) { if ($found = $a->find()) { return $found; } return $found; }"
        ),
        ["null", "\\A", "null"]
    );
}

#[test]
fn leaves_out_a_union_narrowed_by_an_unknown_check() {
    assert_eq!(
        returned("function run(int|string $value) { if (is_numeric($value)) { return $value; } return 1; }"),
        ["-", "int"]
    );
}

#[test]
fn settles_a_loop() {
    assert_eq!(
        returned("function run() { $value = null; foreach ([1] as $item) { $value = 'one'; } return $value; }"),
        ["string|null"]
    );
    assert_eq!(
        returned("function run() { $a = 1; $b = 1; while (rand()) { $b = $a; $a = 'one'; } return $b; }"),
        ["string|int"]
    );
    assert_eq!(
        returned("function run() { $value = 1; while (true) { $value = 'one'; break; } return $value; }"),
        ["string"]
    );
}

#[test]
fn follows_try() {
    assert_eq!(
        returned(
            "function run() { $value = 1; try { $value = 'one'; work(); } catch (\\Exception) { return $value; } return $value; }"
        ),
        ["int|string", "string"]
    );
    assert_eq!(
        returned("function run() { $value = 1; try { work(); } finally { $value = 'one'; } return $value; }"),
        ["-"]
    );
}

#[test]
fn follows_switch() {
    assert_eq!(
        returned(
            "function run($key) { switch ($key) { case 1: $value = 1; break; case 2: $value = 'two'; break;
            default: throw new \\Exception(); } return $value; }"
        ),
        ["string|int"]
    );
}

#[test]
fn narrows_by_switch_true_cases() {
    assert_eq!(
        returned(
            "class A {} class B {} function run(object $value) { switch (true) { case $value instanceof A: return $value;
            case $value instanceof B: return $value; default: return $value; } }"
        ),
        ["\\A", "\\B", "object"]
    );
}

#[test]
fn joins_match_arms() {
    assert_eq!(
        returned(
            "function run($key) { return match ($key) { 1 => 1, 2 => 'two', default => throw new \\Exception() }; }"
        ),
        ["int|string"]
    );
}

#[test]
fn leaves_out_a_variable_written_behind_the_back() {
    assert_eq!(
        returned("function run() { $value = 1; $other = &$value; return $value; }"),
        ["-"]
    );
    assert_eq!(
        returned("function run() { $value = 1; global $value; return $value; }"),
        ["-"]
    );
    assert_eq!(
        returned("function run() { $value = 1; extract([]); return $value; }"),
        ["-"]
    );
    assert_eq!(
        returned("function run() { $value = 1; preg_match('a', 'b', $value); return $value; }"),
        ["-"]
    );
    assert_eq!(
        returned("function change(&$value) {} function run() { $value = 1; change($value); return $value; }"),
        ["-"]
    );
    assert_eq!(
        returned("function keep($value) {} function run() { $value = 1; keep($value); return $value; }"),
        ["int"]
    );
}

#[test]
fn types_calls_by_their_declaration() {
    assert_eq!(
        returned(
            "class A { public function self(): static { return $this; } public function name(): string { return ''; } }
            function run() { $a = new A(); $b = $a->self(); return $b; }
            function name() { $a = new A(); return $a->self()->name(); }"
        ),
        ["static", "string", "\\A", "string"]
    );
}

#[test]
fn types_a_project_function_call_by_its_native_return_type() {
    assert_eq!(
        returned(
            "if (! function_exists('e')) { function e($value): string { return ''; } }
            function &reference(): array { static $items = []; return $items; }
            function documented() { return ''; }
            function run() { return e(1); }
            function items() { return reference(); }
            function untyped() { return documented(); }"
        ),
        ["string", "-", "string", "string", "-", "-"]
    );
}

#[test]
fn splits_an_iterable_into_an_array_and_a_traversable() {
    assert_eq!(
        returned(
            "function run(iterable $other) { if (is_array($other)) { return $other; } return $other; }
            function mixed(iterable|string $other) { if (is_array($other)) { return 1; } return $other; }"
        ),
        ["array", "\\Traversable", "int", "-"]
    );
}

#[test]
fn narrows_a_repeated_call_a_check_proved_truthy() {
    assert_eq!(
        returned(
            "class A { public ?A $next = null; public function next(): ?A { if ($this->next()) { return $this->next(); } return $this->next; } }"
        ),
        ["\\A", "\\A|null"]
    );
}

#[test]
fn types_properties() {
    assert_eq!(
        returned(
            "class A { public function __construct(private string $name) {} public function name() { return $this->name; } }"
        ),
        ["string"]
    );
}

#[test]
fn computes_numbers() {
    assert_eq!(
        returned(
            "function run(int $a, float $b) { $c = $a; $c += 2; if ($a) { return $c; } if ($b) { return $c * $b; } return $a / $c; }"
        ),
        ["int", "float", "int|float"]
    );
}

#[test]
fn types_closures_apart() {
    assert_eq!(
        returned(
            "function run() { $value = 1; $closure = function () use ($value) { return $value; }; $value = 'a'; return $closure; }"
        ),
        ["int", "\\Closure"]
    );
}

/// Each order was read from the union type Rector writes.
#[test]
fn orders_a_union_as_phpstan_merges_paths() {
    let classes = "class A {} class B {} class C {}";
    for (body, expected) in [
        (
            "if (f()) { $x = new A(); } elseif (f()) { $x = new B(); } else { $x = new C(); }",
            "\\C|\\B|\\A",
        ),
        ("$x = new A(); if (f()) { $x = new B(); }", "\\A|\\B"),
        ("f() ? $x = new A() : $x = new B();", "\\A|\\B"),
        (
            "$x = new A(); foreach ([1] as $i) { $x = new B(); if ($i) { $x = new C(); break; } }",
            "\\C|\\B|\\A",
        ),
        (
            "$x = new A(); while (f()) { if (f()) { $x = new C(); break; } $x = new B(); }",
            "\\B|\\C|\\A",
        ),
        (
            "do { $x = new A(); if (f()) { $x = new B(); break; } } while (f());",
            "\\A|\\B",
        ),
        (
            "try { $x = new A(); f(); } catch (\\Exception) { $x = new B(); }",
            "\\B|\\A",
        ),
        (
            "$x = f(); if (! is_array($x) && ! $x instanceof A) { $x = [1]; }",
            "\\A|array",
        ),
    ] {
        assert_eq!(
            returned(&format!("{classes} function run() {{ {body} return $x; }}")),
            [expected],
            "{body}"
        );
    }
}

#[test]
fn leaves_out_a_class_narrowed_to_an_unrelated_one() {
    assert_eq!(
        returned("interface A {} interface B {} function run(A $a) { if ($a instanceof B) { return $a; } return $a; }"),
        ["-", "\\A"]
    );
}

#[test]
fn types_a_call_of_a_local_holding_a_closure_by_what_it_returns() {
    assert_eq!(
        returned(
            "function arrow(bool $flag) { $f = static fn () => $flag ? 'a' : ''; return $f(); }
            function closure() { $f = function () { if (rand()) { return 1; } return 2; }; return $f(); }
            function used() { $f = fn () => 'a'; $g = function () use ($f) { return $f(); }; return $g(); }
            function unknown($value) { $f = fn () => $value; return $f(); }
            function falls_through() { $f = function () { if (rand()) { return 1; } }; return $f(); }
            function generator() { $f = function () { yield 1; return 1; }; return $f(); }
            function joined(bool $flag) { $f = fn () => 1; if ($flag) { $f = fn () => 'a'; } return $f(); }"
        ),
        [
            "string", "int", "int", "int", "string", "string", "-", "int", "-", "int", "-", "-"
        ]
    );
}

#[test]
fn reads_an_item_of_an_array_built_from_literals() {
    assert_eq!(
        returned(
            "class R {}
            class A {
                const ALIASES = ['query' => 'a.query', 'header' => 'a.header'];
                function constant(string $key, bool $flag) {
                    $aliases = self::ALIASES;
                    if ($flag) { $aliases['header'] = 'a.dpop'; }
                    return $aliases[$key];
                }
                function looped(array $names, string $key) {
                    $references = [];
                    foreach ($names as $name) { $references[$name] = new R(); }
                    return $references[$key];
                }
                function appended(string $line, string $key) { $lines = [$line]; $lines[] = 'b'; return $lines[$key]; }
                function literal_key() { $lines = ['a']; return $lines[0]; }
                function unknown(string $key, $value) { $lines = ['a']; $lines[] = $value; return $lines[$key]; }
                function nested(string $key) { $lines = ['a']; $lines['b'][] = 1; return $lines[$key]; }
                function empty(string $key) { $lines = []; return $lines[$key]; }
            }"
        ),
        ["string", "\\R", "string", "-", "-", "string|array", "-"]
    );
}

#[test]
fn reads_the_sign_of_a_callable_call_as_a_number() {
    assert_eq!(
        returned(
            "function narrowed(int|callable $sort) { if (\\is_callable($sort)) { return -$sort(1, 2); } return $sort; }
            function declared(callable $sort) { return +$sort(); }
            function unknown($sort) { return -$sort(); }
            function closure(\\Closure $sort) { return -$sort(); }
            function string(string|callable $sort) { if (\\is_callable($sort)) { return -$sort(); } return 1; }"
        ),
        ["float|int", "int", "int|float", "-", "-", "-", "int"]
    );
}

#[test]
fn negates_a_number_as_a_float_or_int() {
    assert_eq!(
        returned(
            "function minus(int|float $value) { return -$value; }
            function plus(int|float $value) { return +$value; }
            function mixed(null|bool|float $value) { return -$value; }
            function int(int $value) { return -$value; }"
        ),
        ["float|int", "int|float", "float|int", "int"]
    );
}

#[test]
fn makes_an_object_of_a_class_name_a_closure_uses() {
    assert_eq!(
        returned(
            "function used(bool $is) { $class = $is ? \\ArrayObject::class : \\ArrayIterator::class;
                return (function () use ($class) { return new $class(); })(); }"
        ),
        ["-", "\\ArrayObject|\\ArrayIterator"]
    );
}

#[test]
fn narrows_an_item_by_a_literal_key() {
    assert_eq!(
        returned(
            "class A {}
            function ternary(\\ArrayAccess $options) {
                return \\is_object($options['data']) ? $options['data'] : null;
            }
            function checked($values) { if (\\is_array($values[0])) { return $values[0]; } return $values[1]; }
            function joined($values) {
                if (\\is_string($values['a']) || \\is_int($values['a'])) { return $values['a']; }
                return 1;
            }
            function instance(array $values) { if ($values['a'] instanceof A) { return $values['a']; } return null; }
            function written($values) { if (\\is_array($values[0])) { $values = []; return $values[0]; } return 1; }
            function called($values) { if (\\is_array($values[0])) { run(); return $values[0]; } return 1; }
            function other($values, $key) { if (\\is_array($values[0])) { return $values[$key]; } return 1; }"
        ),
        [
            "object|null",
            "array",
            "-",
            "string|int",
            "int",
            "\\A",
            "null",
            "-",
            "int",
            "-",
            "int",
            "-",
            "int",
        ]
    );
}

#[test]
fn narrows_a_list_check() {
    assert_eq!(
        returned(
            "function run(array $config) { $queues = $config['queues'] ?? []; return array_is_list($queues) ? $queues : array_keys($queues); }"
        ),
        ["array"]
    );
    // a value that is no list may still be an array
    assert_eq!(
        returned("function run(?array $value) { if (array_is_list($value)) { return 1; } return $value; }"),
        ["int", "array|null"]
    );
}

#[test]
fn narrows_an_untyped_array_of_a_key_check_either_way() {
    assert_eq!(
        returned(
            "function run($values) { if (array_key_exists('a', $values)) { $x = 1; } return $values; }
            function negated($values) { if (!key_exists('a', $values) || rand()) { $x = 1; } return $values; }
            function after($values) { if (rand() && array_key_exists('a', $values)) { $x = 1; } return $values; }"
        ),
        ["array", "array", "-"]
    );
}

#[test]
fn keeps_an_array_a_native_function_sorts_or_steps_through() {
    assert_eq!(
        returned(
            "function run() { $items = [3, 1]; sort($items); return $items; }
            function last() { $items = [3, 1]; end($items); return $items; }
            function unknown($items) { sort($items); return $items; }
            function other() { $items = [3, 1]; preg_match('/a/', 'a', $items); return $items; }"
        ),
        ["array", "array", "-", "-"]
    );
}

#[test]
fn reads_calls_and_properties_on_an_intersection_by_the_class_declaring_them() {
    let types = "class Job { public int $id; } interface Put { function put(): Job; } interface Peek { function peek(): ?Job; function put(): Job; }
        interface Other { function put(): string; }";
    assert_eq!(
        returned(&format!(
            "{types}
            function put(Put&Peek $client) {{ return $client->put(); }}
            function peek(Put&Peek $client) {{ return $client->peek(); }}
            function id(Put&Peek $client) {{ return $client->put()->id; }}
            function whole(Put&Peek $client) {{ return $client; }}
            function nullable((Put&Peek)|null $client) {{ return $client; }}
            function differing(Put&Other $client) {{ return $client->put(); }}"
        )),
        ["\\Job", "\\Job|null", "int", "\\Put&\\Peek", "\\Put&\\Peek|null", "-"]
    );
}

#[test]
fn reads_a_call_on_a_union_of_classes_declaring_the_method_alike() {
    let classes = "class A { function name(): string { return ''; } function id(): int { return 1; } function copy(): static { return $this; } }
        class B { function name(): string { return ''; } function id(): string { return ''; } function copy(): static { return $this; } }";
    assert_eq!(
        returned(&format!(
            "{classes}
            function name(A|B $value) {{ return $value->name(); }}
            function id(A|B $value) {{ return $value->id(); }}
            function copy(A|B $value) {{ return $value->copy(); }}
            function attributes(\\ReflectionProperty|\\ReflectionMethod $member) {{ return $member->getAttributes(); }}"
        )),
        [
            "string",
            "int",
            "static",
            "string",
            "string",
            "static",
            "string",
            "-",
            "-",
            "array<\\ReflectionAttribute>"
        ]
    );
}

#[test]
fn types_constants_of_the_class() {
    let cases = [
        ("const NAME = 'one';", "string"),
        ("const NAME = 2 * 3;", "int"),
        ("const OTHER = 1.5; const NAME = self::OTHER;", "float"),
        ("const int|string NAME = 5;", "int"),
        ("const OTHER = 1;", "-"),
    ];
    for (constants, expected) in cases {
        let source = format!("class A {{ {constants} function run() {{ return self::NAME; }} }}");
        assert_eq!(returned(&source), [expected], "{constants}");
    }
}

#[test]
fn types_replacing_calls_by_either_subject() {
    let cases = [
        ("$text = str_replace('a', 'b', $text); return $text;", "string|array"),
        (
            "$text = preg_replace('/a/', 'b', $text); return $text;",
            "string|array|null",
        ),
        ("return preg_replace('/a/', 'b', $text) ?? 5;", "string|array|int"),
        (
            "$text = str_replace('a', 'b', $text); $text = str_replace('b', 'c', $text); return $text;",
            "string|array",
        ),
        ("$text = str_replace('a', 'b', $text) . 'x'; return $text;", "-"),
        (
            "$text = str_replace('a', 'b', $text); if (is_string($text)) { return $text; } return 5;",
            "string int",
        ),
        ("$text = strtr($text, []); return $text;", "string"),
    ];
    for (body, expected) in cases {
        let source = format!("function run(string $text) {{ {body} }}");
        assert_eq!(returned(&source).join(" "), expected, "{body}");
    }
}

#[test]
fn adds_an_untyped_read_to_a_number_as_mixed() {
    assert_eq!(
        returned(
            "function run($deleted) { $total = 0; $total += $deleted; return $total; }
            function rate($factor) { $rate = 1.5; $rate *= $factor; return $rate; }
            function each(array $items) { $total = 0; foreach ($items as $item) { $total -= $item; } return $total; }
            function words($name) { $text = 'a'; $text += $name; return $text; }"
        ),
        ["int|float", "float", "int|float", "-"]
    );
}

#[test]
fn narrows_by_is_resource_and_reads_a_finally_by_what_its_try_may_leave() {
    assert_eq!(
        returned(
            "function f($stream) { if (!is_resource($stream)) { return 1; } if (a()) { return $stream; } \
             return is_resource($stream); }"
        ),
        ["int", "resource", "true"]
    );
    // the finally may run from anywhere in its try: it reads what the start and every write there leave
    assert_eq!(
        returned(
            "class Disk { public function write($stream): bool { return true; } }
            function f(Disk $disk, $stream, int $count) { if (!is_resource($stream)) { return 1; } \
             try { return $disk->write($stream); } finally { if (a()) { return $stream; } if (c()) { return $count; } } }"
        ),
        ["true", "int", "bool", "resource", "int"]
    );
    assert_eq!(
        returned("function f(int $count) { try { $count = b(); } finally { if (a()) { return $count; } } }"),
        ["-"]
    );
    assert_eq!(
        returned("function f(int $count) { try { b(); } finally { $count = c(); } return $count; }"),
        ["-"]
    );
}

#[test]
fn adds_an_assignment_or_a_ternary_of_untyped_reads_as_mixed() {
    assert_eq!(
        returned(
            "function run($query) { $total = 0; $total += $count = $query->delete(); return $total; }
            function pick($query, $soft) { $total = 0; $total += $soft ? $query->forceDelete() : $query->delete(); return $total; }
            function one($query, $soft) { $total = 0; $total += $soft ? $query->delete() : 1; return $total; }"
        ),
        ["int|float", "int|float", "-"]
    );
}

/// The returned types of a method body in a class with properties and methods of every kind.
fn returned_in_class(body: &str) -> String {
    let source = format!(
        "class Other {{ public ?string $name = null; public function act(): void {{}} }}
        class A {{
            private ?string $name = null; private int|string|null $id = null; private float $rate = 0.0;
            private readonly ?string $fixed; private $any; private ?array $items = null;
            private ?Other $other = null;
            public ?string $hooked {{ get => null; }}
            private function act(): void {{}}
            /** @return void */ private function documented() {{}}
            /** @phpstan-impure */ private function impure(): int {{ return $value; }}
            private function asks($value): bool {{ return $value; }}
            private function run($value, Other $other) {{ {body} }}
        }}"
    );
    returned(&source)[2..].join(" ")
}

#[test]
fn narrows_a_property() {
    let cases = [
        ("return $this->id;", "int|string|null"),
        (
            "if ($this->name === null) { return 1; } return $this->name;",
            "int string",
        ),
        ("if (! $this->name) { return 1; } return $this->name;", "int string"),
        (
            "if (isset($this->name)) { return $this->name; } return 1;",
            "string int",
        ),
        (
            "if (is_string($this->any)) { return $this->any; } return $this->any;",
            "string -",
        ),
        ("return $this->name ?: 1;", "string|int"),
        (
            "if ($other->name === null) { return 1; } return $other->name;",
            "int string",
        ),
        ("if (is_numeric($this->id)) { return $this->id; } return 1;", "- int"),
        (
            "while ($this->name === null) { $this->act(); } return $this->name;",
            "string",
        ),
    ];
    for (body, expected) in cases {
        assert_eq!(returned_in_class(body), expected, "{body}");
    }
}

#[test]
fn reads_the_last_write_of_a_property() {
    let cases = [
        ("$this->name = 'a'; return $this->name;", "string"),
        ("$this->any = 'a'; return $this->any;", "string"),
        ("if ($value) { $this->any = 'a'; } return $this->any;", "-"),
        ("if ($value) { $this->name = 'a'; } return $this->name;", "string|null"),
        ("$this->name ??= 'a'; return $this->name;", "string"),
        (
            "if (! isset($this->name)) { $this->name = 'a'; } return $this->name;",
            "string",
        ),
        // the value is coerced to the declared type
        ("$this->rate = 1; return $this->rate;", "float"),
        ("$this->name = 1; return $this->name;", "string"),
        ("$this->name = $value; return $this->name;", "string|null"),
        ("$this->items[] = 1; return $this->items;", "array"),
        ("$this->hooked = 'a'; return $this->hooked;", "string|null"),
        ("$other->name = 'a'; $other = $value; return $other->name;", "-"),
        ("$this->any = 'a'; unset($this->any); return $this->any;", "-"),
        ("$this->any = 'a'; $link = &$this->any; return $this->any;", "-"),
        (
            "$this->any = 'a'; preg_match('/a/', 'a', $this->any); return $this->any;",
            "-",
        ),
    ];
    for (body, expected) in cases {
        assert_eq!(returned_in_class(body), expected, "{body}");
    }
}

#[test]
fn resets_a_property_after_a_call_with_side_effects() {
    let checked = |call: &str| {
        returned_in_class(&format!(
            "if ($this->name === null) {{ return 1; }} {call}; return $this->name;"
        ))
    };
    for call in [
        "$this->act()",
        "$this->documented()",
        "$this->impure()",
        "self::act()",
        "$this->$value()",
    ] {
        assert_eq!(checked(call), "int string|null", "{call}");
    }
    for call in ["$this->asks(1)", "$other->act()", "strlen('a')", "new Other()"] {
        assert_eq!(checked(call), "int string", "{call}");
    }
    // what they do to the object is not known
    for call in ["$value->act($this)", "$this->missing()", "other($this)"] {
        assert_eq!(checked(call), "int -", "{call}");
    }
    assert_eq!(
        returned_in_class("if ($this->fixed === null) { return 1; } $this->act(); return $this->fixed;"),
        "int string"
    );
    assert_eq!(
        returned_in_class("if ($other->name === null) { return 1; } $other->act(); return $other->name;"),
        "int string|null"
    );
}

#[test]
fn types_an_instanceof_that_always_holds() {
    assert_eq!(
        returned(
            "class A {}
            final class B extends A {
                function own() { return $this instanceof A; }
                function typed(A $a) { return $a instanceof A; }
                function maybe(?A $a) { return $a instanceof A; }
                function any(object $a) { return $a instanceof A; }
            }"
        ),
        ["true", "true", "bool", "bool"]
    );
}

#[test]
fn narrows_by_assert() {
    assert_eq!(
        returned(
            "class A { function run(string|int|null $value) { assert($value !== null); assert(is_string($value)); return $value; } }"
        ),
        ["string"]
    );
    assert_eq!(
        returned(
            "class A { function run(?object $value) { $this->assertInstanceOf(A::class, $value); return $value; } }"
        ),
        ["\\A"]
    );
}

#[test]
fn types_a_call_on_a_nullable_object_by_its_class() {
    assert_eq!(
        returned(
            "class A { public function name(): string { return ''; } }
            function run(?A $a) { return $a->name(); }"
        ),
        ["string", "string"]
    );
}

#[test]
fn makes_an_object_of_each_class_name_a_literal_gives() {
    assert_eq!(
        returned(
            "class A {} class B {}
            function ternary(bool $flag) { $class = $flag ? A::class : B::class; return new $class(); }
            function joined(bool $flag) { $class = 'A'; if ($flag) { $class = B::class; } return new $class(); }
            function literal() { return new (A::class)(); }
            function unknown(string $class) { return new $class(); }
            function relative() { $class = static::class; return new $class(); }"
        ),
        ["\\A|\\B", "\\A|\\B", "\\A", "object", "object"]
    );
}

#[test]
fn tells_a_call_typed_by_its_declaration() {
    let source = "<?php
        class A {
            public function next(): ?A { return null; }
            /** @return A */
            public function documented(): ?A { return $this; }
            /** @template T of A @return T */
            public function template(): ?A { return $this; }
            public function untyped() { return null; }
        }
        function run(A $a) {
            return [$a->next(), $a?->next(), $a->documented(), $a->template(), $a->untyped(), $a->missing()];
        }";
    let declared = with_root(source, |_, root| {
        let mut signatures = Collector::new();
        signatures.collect(root);
        let types = TypeMap::of(root, Some(&signatures));
        let mut declared = Vec::new();
        inspect(root, &mut |node| {
            if matches!(node, Node::ExprMethodCall(_) | Node::ExprNullsafeMethodCall(_)) {
                declared.push(types.is_declared_call(node));
            }
            true
        });
        declared
    });
    assert_eq!(declared, [true, true, true, false, false, false]);
}

#[test]
fn keeps_a_nullable_call_repeated_only_in_assignments() {
    assert_eq!(
        returned(
            "class A { public function next(): ?A { return null; } }
            function run(A $a) { $b = $a->next(); $b = $a->next(); return $b; }
            function checked(A $a) { $b = $a->next(); if ($a->next()) { return $b; } return $a->next(); }"
        ),
        ["null", "\\A|null", "-", "null"]
    );
}

#[test]
fn keeps_a_call_repeated_where_none_is_checked() {
    assert_eq!(
        returned(
            "class A { public function done(): bool { return true; } public function log($done) {} }
            function run(A $a) { $a->log($a->done()); return $a->done(); }
            function checked(A $a) { if ($a->done()) { $a->log(1); } return $a->done(); }"
        ),
        ["true", "bool", "-"]
    );
}

#[test]
fn keeps_what_a_call_of_a_method_named_by_an_expression_takes() {
    assert_eq!(
        returned(
            "class A {} class B { public function run(string $name) { $a = new A(); $this->{$name}($a); B::$name($a); return $a; } }"
        ),
        ["\\A"]
    );
}

#[test]
fn reads_an_item_of_a_list_of_strings_as_a_string() {
    assert_eq!(
        returned(
            "function run($s) { return explode('|', $s, 3)[0]; }\nfunction other($s) { return explode(' ', $s)[2] ?? null; }\nfunction split($s) { return str_split($s)[1]; }\nfunction parts($s) { return preg_split('/,/', $s)[0]; }"
        ),
        ["string", "string|null", "string", "-"]
    );
}

#[test]
fn reads_an_item_of_preg_split_as_a_string_or_an_array() {
    assert_eq!(
        returned(
            "function run($s) { foreach (preg_split('/,/', $s) as $part) { return $part; } return ''; }
            function joined($s) { foreach (preg_split('/,/', $s) as $part) { return 'a' . $part; } return ''; }
            function other($s) { foreach (explode(',', $s) as $part) { return 'a' . $part; } return ''; }"
        ),
        ["string|array", "string", "-", "string", "string", "string"]
    );
}

#[test]
fn reads_an_object_cast_as_the_object_or_a_std_class() {
    assert_eq!(
        returned(
            "class A {}
            function run($value) { return (object) $value; }
            function items(array $items) { return (object) $items; }
            function kept(A $a) { return (object) $a; }
            function either(?A $a) { return (object) $a; }
            function called() { return (object) call(); }"
        ),
        ["\\stdClass", "\\stdClass", "\\A", "-", "-"]
    );
}

#[test]
fn bounds_a_type_check_call_by_bool() {
    with_root("<?php\nfunction run($value) { return is_int($value); }", |_, root| {
        let types = TypeMap::of(root, None);
        inspect(root, &mut |node| {
            if let Node::StmtReturn(statement) = node
                && let Some(expr) = &statement.expr
            {
                assert_eq!(types.get(expr), None);
                assert_eq!(types.bound(expr), Some(&super::Type::bool()));
            }
            true
        });
    });
}

#[test]
fn bounds_a_ternary_branch_no_path_reaches() {
    let source = "<?php\nclass A { function run() { return $unset ? $this->ask() : false; } function ask(): bool {} }";
    with_root(source, |_, root| {
        let mut signatures = Collector::new();
        signatures.collect(root);
        let types = TypeMap::of(root, Some(&signatures));
        let mut bounds = Vec::new();
        inspect(root, &mut |node| {
            if let Node::ExprMethodCall(_) = node {
                bounds.push((types.get(node).is_some(), types.bound(node).cloned()));
            }
            true
        });
        assert_eq!(bounds, [(false, Some(super::Type::bool()))]);
    });
}

#[test]
fn reads_the_declared_type_of_a_parameter_taking_a_variable_by_reference() {
    let cases = [
        ("function fill(array &$items) {}", "array"),
        ("function fill(?int &$items) {}", "int|null"),
        ("function fill(&$items) {}", "-"),
        ("function fill(array $items) {}", "string"),
    ];
    for (declaration, expected) in cases {
        let source = format!("{declaration} function run(string $value) {{ fill($value); return $value; }}");
        assert_eq!(returned(&source), [expected], "{declaration}");
    }
    assert_eq!(
        returned(
            "class Box { function fill(array &$items) {} function run() { $this->fill($value); return $value; } }"
        ),
        ["array"]
    );
}

#[test]
fn reads_an_item_of_the_matches_of_preg_match_as_a_string() {
    assert_eq!(
        returned(
            "function first($text) { preg_match('/a/', $text, $matches); return $matches[0]; }
            function either($text) { preg_match('/(a)/', $text, $matches); return $matches[1] ?? $matches[0]; }
            function found($text) { if (! preg_match('/a/', $text, $matches)) { throw new Exception(); } return $matches[0]; }"
        ),
        ["string", "string", "string"]
    );
    // a flag changes what the items hold, no match leaves no item, and PHPStan may know more of the array itself
    assert_eq!(
        returned(
            "function flagged($text) { preg_match('/a/', $text, $matches, PREG_OFFSET_CAPTURE); return $matches[0]; }
            function missed($text) { if (! preg_match('/a/', $text, $matches)) { return $matches[0]; } return 'a'; }
            function written($text) { preg_match('/a/', $text, $matches); $matches[0] = 1; return $matches[0]; }
            function whole($text) { preg_match('/a/', $text, $matches); return $matches; }
            function all($text) { preg_match_all('/a/', $text, $matches); return $matches[0]; }
            function shifted($text) { preg_match('/a/', $text, $matches); array_shift($matches); return $matches; }"
        ),
        ["-", "-", "string", "-", "-", "-", "-"]
    );
}

#[test]
fn reads_an_item_of_the_matches_preg_replace_callback_passes_as_a_string() {
    assert_eq!(
        returned(
            "preg_replace_callback('/a/', function ($m) { return $m[0]; }, 'a');
            preg_replace_callback('/a/', function (array $m) { return $m[1] ?? $m[0]; }, 'a', 1, $count);"
        ),
        ["string", "string"]
    );
    // flags change what the items hold, and a declared type or a default stays
    assert_eq!(
        returned(
            "preg_replace_callback('/a/', function ($m) { return $m[0]; }, 'a', -1, $count, PREG_OFFSET_CAPTURE);
            preg_replace_callback('/a/', function (iterable $m) { return $m[0]; }, 'a');
            preg_replace_callback('/a/', function ($m = []) { return $m[0]; }, 'a');
            preg_replace_callback('/a/', function ($a, $m) { return $m[0]; }, 'a');
            array_map(function ($m) { return $m[0]; }, []);"
        ),
        ["-", "-", "-", "-", "-"]
    );
}

#[test]
fn reads_what_var_export_and_print_r_give_by_their_return_flag() {
    assert_eq!(
        returned(
            "function a($v) { return var_export($v, true); }
            function b($v) { return print_r(return: true, value: $v); }
            function c($v) { return var_export($v); }
            function d($v) { return print_r($v, 1); }
            function e($v, bool $flag) { return var_export($v, $flag); }
            function f($v, $flag) { return highlight_string($v, $flag); }"
        ),
        ["string", "string", "null", "true", "string|null", "string|true"]
    );
}

#[test]
fn narrows_a_callable_or_an_iterable_by_a_string_or_array_check() {
    assert_eq!(
        returned(
            "function name(callable|string|null $value) { if (is_string($value)) { return $value; } return $value; }
            function items(iterable|int $value) { return is_array($value) ? $value : []; }
            function count(callable|int $value) { if (is_int($value)) { return $value; } return 1; }"
        ),
        ["string", "-", "array", "-", "int"]
    );
}

#[test]
fn reads_an_item_of_an_array_literal_by_the_type_its_items_share() {
    assert_eq!(
        returned(
            "function name($key) { return ['a' => 'first', 'b' => 'second',][$key]; }
            function count($key) { return [1, 2, 3][$key]; }
            function mixed($key) { return ['a' => 'first', 'b' => 2][$key]; }
            function unknown($key, $value) { return ['a' => 'first', 'b' => $value][$key]; }
            function spread($key, array $more) { return ['a', ...$more][$key]; }
            function none($key) { return [][$key]; }"
        ),
        ["string", "int", "-", "-", "-", "-"]
    );
}

#[test]
fn narrows_what_names_an_existing_class_to_a_string() {
    assert_eq!(
        returned(
            "function name($class) { if (class_exists($class)) { return $class; } return $class; }
            function contract(?string $name) { return interface_exists($name) ? $name : $name; }"
        ),
        ["string", "-", "string|null"]
    );
}

#[test]
fn narrows_an_object_check() {
    assert_eq!(
        returned(
            "function name($value) { if (is_object($value)) { return $value::class; } return $value; }
            function named($value) { if (is_object($value)) { return get_class($value); } return get_class($value); }
            function item(Item|string $value) { if (is_object($value)) { return $value; } return $value; }
            function call(callable|string $value) { if (is_object($value)) { return $value; } return $value; }"
        ),
        ["string", "-", "string", "-", "\\Item", "string", "-", "-"]
    );
}

#[test]
fn bounds_the_operand_no_path_reaches() {
    with_root(
        "<?php\nfunction run(int $a, int $b) { return $a === null && $b < 1; }",
        |_, root| {
            let types = TypeMap::of(root, None);
            let mut bounds = Vec::new();
            inspect(root, &mut |node| {
                if let Node::ExprBinarySmaller(smaller) = node
                    && let Some(left) = &smaller.left
                {
                    bounds.push((
                        types.get(left).is_some(),
                        types.bound(left).map(|known| known.members()),
                    ));
                }
                true
            });
            assert_eq!(bounds, [(false, Some(vec!["int".to_string()]))]);
        },
    );
}

#[test]
fn leaves_out_a_call_php_80_changed_before_it() {
    let source =
        "<?php\nfunction cut($text) { return substr($text, 1); } function size($text) { return strlen($text); }";
    with_root(source, |_, root| {
        let returned = |types: &TypeMap| {
            let mut found = Vec::new();
            inspect(root, &mut |node| {
                if let Node::StmtReturn(statement) = node
                    && let Some(expr) = &statement.expr
                {
                    found.push(types.get(expr).map(|known| known.members().join("|")));
                }
                true
            });
            found
        };
        let string = Some("string".to_string());
        let int = Some("int".to_string());
        assert_eq!(returned(&TypeMap::for_php(root, None, false)), [string, int.clone()]);
        assert_eq!(returned(&TypeMap::for_php(root, None, true)), [None, int]);
    });
}

#[test]
fn types_a_constant_of_a_native_class() {
    assert_eq!(returned("function run() { return \\PDO::PARAM_INT; }"), ["int"]);
}

#[test]
fn types_a_call_through_a_local_holding_native_function_names() {
    let cases = [
        ("$name = 'strlen'; return $name($text);", "int"),
        (
            "$name = $text ? 'mb_substr' : 'substr'; return $name($text, 1);",
            "string",
        ),
        ("$name = 'strlen'; $name = $text; return $name($text);", "-"),
        ("$name = $text ? 'strlen' : 'trim'; return $name($text);", "-"),
        // the names a loop joins stay the same on every pass
        (
            "$name = 'trim'; foreach ([1] as $item) { if ($item) { $name = 'ltrim'; } } return $name($text);",
            "string",
        ),
    ];
    for (body, expected) in cases {
        assert_eq!(
            returned(&format!("function run(string $text) {{ {body} }}")),
            [expected],
            "{body}"
        );
    }
}

#[test]
fn narrows_an_untyped_variable_by_the_checks_that_failed() {
    assert_eq!(
        returned(
            "function run($value) {
                if (is_null($value) || is_bool($value)) { return 1; }
                if (is_numeric($value)) { return 2; }
                if (is_scalar($value)) { return $value; }
                return 3;
            }"
        ),
        ["int", "int", "string", "int"]
    );
    assert_eq!(
        returned(
            "function run(int|float|string|null $value) {
                if (is_numeric($value)) { return 1; }
                return $value;
            }"
        ),
        ["int", "string|null"]
    );
}

#[test]
fn narrows_by_a_webmozart_assertion_of_a_scalar() {
    assert_eq!(
        returned(
            "use Webmozart\\Assert\\Assert;
            function run($limit) { Assert::integer($limit); return $limit; }
            function other(?int $page) { Assert::notNull($page); return $page; }"
        ),
        ["int", "int"]
    );
}

#[test]
fn narrows_a_truthy_int_to_two_ranges() {
    assert_eq!(
        returned("function run(int $count) { if ($count) { return $count; } return $count; }"),
        ["int<min, -1>|int<1, max>", "int"]
    );
    // any int again where the paths meet
    assert_eq!(
        returned("function run(int $count) { if ($count) { echo 1; } return $count; }"),
        ["int"]
    );
}

/// Whether the variable each `return` reads still holds the expression it was assigned.
fn holds_value(source: &str) -> Vec<bool> {
    with_root(&format!("<?php\n{source}"), |_, root| {
        let types = TypeMap::of(root, None);
        let mut found = Vec::new();
        inspect(root, &mut |node| {
            if let Node::StmtReturn(statement) = node
                && let Some(expr) = &statement.expr
            {
                found.push(types.value_id(expr).is_some());
            }
            true
        });
        found
    })
}

#[test]
fn follows_the_expression_a_variable_was_assigned() {
    let cases = [
        ("$a = find(); return $a;", true),
        ("$a = find(); $a = other(); return ($a);", true),
        ("$a = find(); log($a); return $a;", true),
        ("$a = find(); end($a); return $a;", true),
        ("$a = find(); sort($a); return $a;", false),
        ("$a = find(); $a .= 'x'; return $a;", false),
        ("$a = find(); if ($b) { $a = other(); } return $a;", false),
        ("$a = find(); foreach ($b as $item) { $a = other(); } return $a;", false),
        ("$a = find(); $c = &$a; return $a;", false),
        ("return $b;", false),
    ];
    for (body, expected) in cases {
        assert_eq!(
            holds_value(&format!("function run($b) {{ {body} }}")),
            [expected],
            "{body}"
        );
    }
}

#[test]
fn types_a_value_piped_into_a_native_function() {
    assert_eq!(
        returned("function run($value) { return $value |> is_string(...); }"),
        ["bool"]
    );
    assert_eq!(returned("function run($value) { return $value |> other(...); }"), ["-"]);
    assert_eq!(
        returned("function run($value) { return $value |> strlen(...); }"),
        ["int"]
    );
}

#[test]
fn keeps_an_array_an_array_once_an_item_of_it_goes_by_reference() {
    assert_eq!(
        returned(
            "class Views { private static function add(array &$views): void {} private static function run(array $views, string $key) { self::add($views[$key]); return $views; } }"
        ),
        ["array"]
    );
}

#[test]
fn types_the_locals_beside_a_parse_str_into_a_result() {
    assert_eq!(
        returned("function run(string $query) { $count = 1; parse_str($query, $result); return $count; }"),
        ["int"]
    );
}

#[test]
fn types_a_called_object_by_its_invoke_method() {
    assert_eq!(
        returned(
            "class Dumper { public function __invoke(mixed $v): string { return ''; } }
            function run() { $dump = new Dumper(); return $dump(1); }
            function other(\\Closure $dump) { return $dump(1); }"
        ),
        ["string", "string", "-"]
    );
}

#[test]
fn types_a_call_returning_self_by_the_declaring_class() {
    let classes = "class Base { public static function make(): self { return new self(); } }
        class Child extends Base {}
        class Own { public static function make(): self { return new self(); } public function with(): self { return $this; } }";
    for (call, expected) in [
        ("Own::make()", "\\Own"),
        ("(new Own())->with()", "\\Own"),
        // a parent declares it, whose `self` this pass does not look for
        ("Child::make()", "-"),
    ] {
        let types = returned(&format!("{classes} function run() {{ return {call}; }}"));
        assert_eq!(types.last().map(String::as_str), Some(expected), "{call}");
    }
}

#[test]
fn narrows_this_by_a_check() {
    assert_eq!(
        returned(
            "class Foo {} class App { function run() { assert($this instanceof Foo); return $this; } function other() { return $this; } }"
        ),
        ["\\Foo", "static"]
    );
}

#[test]
fn narrows_a_repeated_call_until_something_may_change_it() {
    let run = |body: &str| {
        returned(&format!(
            "class A {{ public function name(): ?string {{ return null; }} public function touch(): static {{ return $this; }} }}
            function run(A $a, A $b) {{ {body} }}"
        ))
        .pop()
        .unwrap_or_default()
    };
    assert_eq!(run("if ($a->name() !== null) { return $a->name(); }"), "string");
    assert_eq!(
        run("if (null === $a->name()) { return 1; } return $a->name();"),
        "string"
    );
    assert_eq!(run("if (empty($a->name())) { return 1; } return $a->name();"), "string");
    assert_eq!(
        run("if ($a->name() !== null) { $b->touch(); return $a->name(); }"),
        "string"
    );
    for change in ["$a->touch();", "$a = $b;", "touch($a); $a->touch();", "$a->title = '';"] {
        assert_eq!(
            run(&format!("if ($a->name() !== null) {{ {change} return $a->name(); }}")),
            "-"
        );
    }
    assert_eq!(run("if ($a->name() !== null) { return $b->name(); }"), "-");
}

#[test]
fn types_a_call_on_an_object_or_false_by_its_class() {
    assert_eq!(
        returned(
            "class A { public static function find(): A|false { return false; } public function name(): string { return ''; } }
            function run() { return A::find()->name(); }"
        ),
        ["false", "string", "string"]
    );
}

#[test]
fn types_the_key_of_an_xml_element_as_a_string() {
    assert_eq!(
        returned(
            "function run(\\SimpleXMLElement $node) { foreach ($node->children() as $name => $child) { return $name; } }
            function maybe(?\\SimpleXMLElement $node) { foreach ($node ? $node->children() : [] as $name => $child) { return $name; } }
            function items(array $items) { foreach ($items as $name => $child) { return $name; } }"
        ),
        ["string", "string", "-"]
    );
}

#[test]
fn narrows_a_number_by_is_numeric_and_greater_than() {
    assert_eq!(
        returned(
            "function price(float|array|null $price) { if (is_numeric($price)) { return $price; } }
            function text(float|string $price) { if (is_numeric($price)) { return $price; } }
            function store(?int $store) { if ($store > 0) { return $store; } }"
        ),
        ["float", "-", "int"]
    );
}

#[test]
fn reads_a_static_property_a_coalescing_write_alone_narrows_by_its_declared_type() {
    assert_eq!(
        returned(
            "class Once { protected static ?self $instance = null; protected static $plain; public static function instance() { return static::$instance ??= new static(); } public static function a() { return static::$plain ??= new static(); } public static function b() { static::$instance = null; return static::$instance ??= new static(); } public static function c() { return self::$instance ?? new self(); } }"
        ),
        ["\\Once|static", "-", "-", "-"]
    );
}

#[test]
fn narrows_an_identical_check_against_a_scalar_constant_as_against_its_value() {
    assert_eq!(
        returned(
            "class A { const X = 1; const LIST = [1];
            function constant(int|callable $sort) { if (self::X === $sort) { return $sort; } return $sort; }
            function literal(int|callable $sort) { if (1 === $sort) { return $sort; } return $sort; }
            function array(int|callable $sort) { if (self::LIST === $sort) { return 1; } return $sort; }
            }"
        ),
        [
            "int",
            "int|callable",
            "int",
            "int<min, 0>|int<2, max>|callable",
            "int",
            "-"
        ]
    );
}

#[test]
fn types_the_keys_and_items_of_an_iterated_list() {
    assert_eq!(
        returned(
            "function split($s) { foreach (explode(',', $s) as $i => $part) { return $i; } }
            function item($s) { $parts = explode(',', $s); foreach ($parts as $i => $part) { return $part; } }
            function key_of($s) { $parts = explode(',', $s); foreach ($parts as $i => $part) { return $i; } }
            function files($dir) { $files = scandir($dir); foreach ($files as $file) { return $file; } }
            function trace() { foreach (debug_backtrace() as $i => $frame) { return $i; } }
            function fields() { foreach (['city', 'country'] as $field) { return $field; } }
            function named() { foreach (['a' => 1, 'b' => 'x'] as $name => $value) { return $name; } }
            function mixed() { foreach (['a' => 1, 'b' => 'x'] as $name => $value) { return $value; } }"
        ),
        [
            "int",
            "string",
            "int",
            "string",
            "int",
            "string",
            "string",
            "int|string"
        ]
    );
}

#[test]
fn leaves_the_items_of_a_list_written_since() {
    assert_eq!(
        returned(
            "function added($s, $v) { $parts = explode(',', $s); $parts[] = $v; foreach ($parts as $part) { return $part; } }
            function sorted() { $names = ['a' => 1]; sort($names); foreach ($names as $name => $value) { return $name; } }
            function spread($v) { foreach (['a', ...$v] as $value) { return $value; } }
            function numeric() { foreach (['1' => 1] as $key => $value) { return $key; } }
            function passed(array $items) { foreach ($items as $item) { return $item; } }
            function either($s, $v) { $parts = explode(',', $s); if ($v) { $parts = $v; } foreach ($parts as $part) { return $part; } }
            function referenced($v) { $parts = ['a']; foreach ($parts as &$part) { $part = $v; return $part; } }"
        ),
        ["-", "-", "-", "-", "-", "-", "-"]
    );
}

#[test]
fn reads_the_file_scope_after_a_leading_include() {
    let closure = "function () use ($value) { return $value; };";
    for leading in [
        "require __DIR__ . '/vendor/autoload.php';",
        "namespace App; use Some\\Name; ini_set('a', '1'); require_once 'a.php';",
        "if (is_file('a.php')) { include 'a.php'; }",
    ] {
        assert_eq!(
            returned(&format!("{leading} $value = 'one'; $run = {closure}")),
            ["string"],
            "{leading}"
        );
    }
}

#[test]
fn skips_the_file_scope_an_include_may_write() {
    for code in [
        "$value = 'one'; require 'a.php'; $run = function () use ($value) { return $value; };",
        "$value = 'one'; $run = function () use ($value) { return $value; }; require 'a.php';",
        "require $path; $value = 'one'; $run = function () use ($value) { return $value; };",
        "require 'a.php'; $run = function () use ($value) { return $value; };",
        "require 'a.php'; if (run()) { $value = 'one'; } $run = function () use ($value) { return $value; };",
        "require 'a.php'; $value = 'one'; extract([]); $run = function () use ($value) { return $value; };",
    ] {
        assert_eq!(returned(code), ["-"], "{code}");
    }
}

#[test]
fn widens_a_local_a_passed_closure_takes_by_reference() {
    let cases = [
        (
            "$total = 0; $items->each(function () use (&$total) { $total++; }); return $total;",
            "int",
        ),
        (
            "$total = 0; $items->each(function () use (&$total) { $total = 'x'; }); return $total;",
            "string|int",
        ),
        (
            "$found = []; run([function ($item) use (&$found) { $found[] = $item; }]); return $found;",
            "array",
        ),
        (
            "$items->each(function () use (&$total) { $total = 1; }); return $total;",
            "int|null",
        ),
        // calling a closure held in a variable widens it again, which the pass does not follow
        (
            "$total = 0; $add = function () use (&$total) { $total = 'x'; }; $total = 1; $add(); return $total;",
            "-",
        ),
    ];
    for (body, expected) in cases {
        assert_eq!(
            returned(&format!("function run($items) {{ {body} }}")),
            [expected],
            "{body}"
        );
    }
}

#[test]
fn narrows_an_int_other_than_a_literal_to_the_ranges_around_it() {
    assert_eq!(
        returned(
            "function run(int $count) { if (0 === $count) { return 1; } return $count; }
            function other(int $count) { if ($count !== 5) { return $count; } return 2; }
            function compared(int $count) { if (0 === $count) { return 1; } return 0 !== $count; }
            function again(int $count) { if (0 === $count) { return 1; } return $count === 0; }
            function joined(int $count) { if (0 === $count) { echo 1; } return $count; }
            function range(int $count) { if ($count) { if ($count === 1) { return $count; } } return 3; }
            function compared_to_int(int $count, int $limit) { if (0 === $count) { return 1; } if ($limit >= $count) { echo 1; } return $count; }"
        ),
        [
            "int",
            "int<min, -1>|int<1, max>",
            "int<min, 4>|int<6, max>",
            "int",
            "int",
            "true",
            "int",
            "false",
            "int",
            "int<1, max>",
            "int",
            "int",
            "int<min, -1>|int<1, max>"
        ]
    );
}

#[test]
fn makes_an_object_of_the_class_string_a_subclass_check_proves() {
    assert_eq!(
        returned(
            "function run($name) { if (is_string($name) && is_subclass_of($name, Countable::class)) { return new $name; } return null; }"
        ),
        ["\\Countable", "null"]
    );
}

/// What PHPStan reads each returned expression as in source order, `-` for one the pass does not know.
fn documented(source: &str) -> Vec<String> {
    with_root(&format!("<?php\n{source}"), |_, root| {
        let mut signatures = Collector::new();
        signatures.collect(root);
        let types = TypeMap::of(root, Some(&signatures));
        let mut found = Vec::new();
        inspect(root, &mut |node| {
            if let Node::StmtReturn(statement) = node
                && let Some(expr) = &statement.expr
            {
                let known = types.documented(expr);
                found.push(known.map_or("-".to_string(), |known| known.members().join("|")));
            }
            true
        });
        found
    })
}

#[test]
fn reads_an_item_of_a_captured_array_literal() {
    assert_eq!(
        returned(
            "function run() { $items = [[1], 'two', 'key' => 3]; $run = function () use ($items) { log_it(); \
             if (a()) { return $items[0]; } if (b()) { return $items['key']; } return $items[5]; }; }"
        ),
        ["array", "int", "-"]
    );
    assert_eq!(
        returned(
            "function run() { $items = [[1]]; $run = function () use ($items) { $items[0] = 1; return $items[0]; }; }"
        ),
        ["-"]
    );
    assert_eq!(
        returned("function run() { $items = [[1]]; $run = function () use (&$items) { return $items[0]; }; }"),
        ["-"]
    );
}

#[test]
fn types_a_call_of_a_captured_closure_by_its_declared_return_type() {
    assert_eq!(
        returned(
            "function run() { $replace = function ($value): ?string { return $value; }; \
             return function ($value) use ($replace) { return $replace($value); }; }"
        ),
        ["-", "Closure", "string|null"].map(|known| known.replace("Closure", "\\Closure"))
    );
}

#[test]
fn reads_a_foreach_value_by_the_documented_items() {
    let classes = "class Item { public function getName(): ?string {} } \
                   class Box { /** @return Item[] */ public function getItems(): array {} }";
    assert_eq!(
        documented(&format!(
            "{classes} function run(Box $box) {{ foreach ($box->getItems() as $item) {{ \
             $run = function () use ($item) {{ return $item; }}; }} }}"
        )),
        ["\\Item"]
    );
}

#[test]
fn documents_array_unique_and_array_merge() {
    let class = |body: &str| {
        format!(
            "class Foo {{ /** @param array<int|string> $ids @param string[] $names */ function run(array $ids, array $names) {{ {body} }} }}"
        )
    };
    assert_eq!(documented(&class("return array_unique($ids);")), ["array<int|string>"]);
    assert_eq!(
        documented(&class("return array_merge($names, $names);")),
        ["array<string>"]
    );
    assert_eq!(documented(&class("return array_merge($names, $other);")), ["array"]);
}

#[test]
fn reads_the_var_tag_of_a_promoted_property() {
    assert_eq!(
        documented(
            "class Foo { public function __construct(/** @var array<string> */ #[Bar] private readonly array $items) {} \
             function run() { return $this->items; } }"
        ),
        ["array<string>"]
    );
}

#[test]
fn reads_a_template_by_what_the_passed_closure_returns() {
    let class = "class Crawler { public function attr(string $name): ?string {} \
                 /**\n * @template R of mixed\n * @param \\Closure(static, int):R $closure\n * @return list<R>\n */ \
                 public function each(\\Closure $closure): array {} }";
    assert_eq!(
        documented(&format!(
            "{class} function run(Crawler $crawler) {{ return $crawler->each(function ($node) {{ return $node->attr('value'); }}); }}"
        )),
        ["array<int, string|null>", "string|null"]
    );
    let spaced = class.replace("int):R", "int): R");
    assert_eq!(
        documented(&format!(
            "{spaced} function run(Crawler $crawler) {{ return $crawler->each(fn ($node) => $node->attr('value')); }}"
        )),
        ["array<int, string|null>"]
    );
    assert_eq!(
        documented(&format!(
            "{class} function run(Crawler $crawler, $callback) {{ return $crawler->each($callback); }}"
        )),
        ["array"]
    );
}

#[test]
fn keeps_a_union_after_instanceof_of_a_class_below_one_member() {
    let classes = "abstract class Shape {} class Circle extends Shape {} class Color {}";
    assert_eq!(
        returned(&format!(
            "{classes} function run(Shape|Color $value) {{ if ($value instanceof Circle) {{ paint(); }} return $value; }}"
        )),
        ["\\Shape|\\Color"]
    );
    // an object of both joins back as the interface
    assert_eq!(
        returned(
            "interface Shape {} interface Color {} function run(Shape $value) { if ($value instanceof Color) { paint(); } return $value; }"
        ),
        ["\\Shape"]
    );
}

#[test]
fn joins_an_intersection_with_the_objects_it_was_made_of() {
    assert_eq!(
        returned(
            "interface User { function roles(): array; } interface Password {}
            function inner(User $user) { if ($user instanceof Password) { return $user; } return $user; }
            function joined(User $user) { if ($user instanceof Password) { echo 1; } return $user; }
            function exited(User $a, User $b) {
                if ($a instanceof Password || $b instanceof Password) {
                    if (!$a instanceof Password || !$b instanceof Password) { return 1; }
                }
                return $b;
            }
            function nullable(?User $user) { if ($user instanceof Password) { echo 1; } return $user; }
            function written(User $user, $x) { if ($user instanceof Password) { $user = $x; } return $user; }"
        ),
        ["-", "\\User", "\\User", "int", "\\User", "\\User|null", "-"]
    );
}

#[test]
fn narrows_by_the_check_a_bool_variable_was_assigned() {
    assert_eq!(
        returned(
            "class Foo {}
            function separate(?Foo $h) { $isNew = null === $h; if ($isNew) { return $h; } return $h; }
            function inline(?Foo $h) { if ($isNew = null === $h) { $h = new Foo(); } return $h; }
            function negated(?Foo $h) { if (!$has = null !== $h) { $h = new Foo(); } return $h; }
            function later(?Foo $h) { $isNew = null === $h; echo 1; if (!$isNew) { return $h; } return 1; }
            function rewritten(?Foo $h, $x) { $isNew = null === $h; $h = $x ? null : new Foo(); if ($isNew) { return $h; } return 1; }
            function flag(?Foo $h) { $isNew = null === $h; $isNew = true; if ($isNew) { return $h; } return 1; }
            function joined(?Foo $h, $x) { $isNew = null === $h; if ($x) { $h = new Foo(); } if (!$isNew) { return $h; } return 1; }"
        ),
        [
            "null",
            "\\Foo",
            "\\Foo",
            "\\Foo",
            "\\Foo",
            "int",
            "null|\\Foo",
            "int",
            "\\Foo|null",
            "-",
            "\\Foo|null",
            "int"
        ]
    );
}

#[test]
fn narrows_a_documented_parameter_by_is_countable_and_abs() {
    let class = |body: &str| {
        format!("class P {{ /** @param int|array|\\Countable $count */ public function a($count) {{ {body} }} }}")
    };
    assert_eq!(
        documented(&class("if (is_countable($count)) { return $count; } return $count;")),
        ["array|\\Countable", "int"]
    );
    // one path counts, the other leaves the int: PHPStan joins both
    assert_eq!(
        documented(&class(
            "if (is_countable($count)) { $count = count($count); } return $count;"
        )),
        ["int"]
    );
    assert_eq!(
        documented(&class(
            "if (is_countable($count)) { $count = count($count); } return abs($count);"
        )),
        ["int<0, max>"]
    );
    // another class may be countable or not
    let other = "class P { /** @param int|\\Foo $count */ public function a($count) { \
                 if (is_countable($count)) { return $count; } return $count; } }";
    assert_eq!(documented(other), ["int|\\Foo", "int|\\Foo"]);
    assert_eq!(
        documented("function f(float $value) { return abs($value); } function g($value) { return abs($value); }"),
        ["float", "float|int"]
    );
}

#[test]
fn reads_the_items_of_the_array_a_built_in_method_returns() {
    assert_eq!(
        returned(
            "class Reads {
            function first($target) { $attributes = (new \\ReflectionClass($target))->getAttributes(); return $attributes[0]->newInstance(); }
            function each(\\ReflectionClass $class) { foreach ($class->getTraits() as $trait) { return $trait->getName(); } return ''; }
            function all(\\ReflectionClass $class) { return $class->getMethods(); } }"
        ),
        ["object", "string", "string", "array<\\ReflectionMethod>"]
    );
}
