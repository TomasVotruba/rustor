<?php

declare(strict_types=1);

/*
 * Generates crates/rustor-types/src/classsignature/stubs.php: the signatures of the vendor classes rustor knows when
 * a project does not install them, with the method bodies left out.
 *
 * Usage: php scripts/generate_vendor_stubs.php <rector-src> <nette-application> <nette-component-model> <symfony-validator> <symfony-http-kernel>
 *
 * Reads nikic/php-parser, phpunit/phpunit and nette/utils from the vendor of rector-src, which also loads the parser.
 * The validator constraints come from symfony/validator and the cache warmers from symfony/http-kernel, at the
 * versions rector-symfony tests with.
 * A class gets the members of the traits it uses written in, so it reads as one declaration. The native interfaces
 * the classes implement are written from reflection.
 */

use PhpParser\Node;
use PhpParser\NodeTraverser;
use PhpParser\NodeVisitor\NameResolver;
use PhpParser\NodeVisitorAbstract;
use PhpParser\ParserFactory;
use PhpParser\PrettyPrinter\Standard;

if ($argc !== 6) {
    fwrite(STDERR, "Usage: php scripts/generate_vendor_stubs.php <rector-src> <nette-application> <nette-component-model> <symfony-validator> <symfony-http-kernel>\n");
    exit(1);
}

[, $rector, $application, $componentModel, $validator, $httpKernel] = $argv;
$vendor = $rector . '/vendor';
require $vendor . '/autoload.php';

const PHPUNIT = '/phpunit/phpunit/src/Framework';
const PHP_PARSER = '/nikic/php-parser/lib/PhpParser';

$files = [
    $vendor . PHP_PARSER . '/Node.php',
    $vendor . PHP_PARSER . '/NodeAbstract.php',
    $vendor . PHP_PARSER . '/Node/Stmt.php',
    $vendor . PHP_PARSER . '/Node/Stmt/If_.php',
    $vendor . PHPUNIT . '/Assert.php',
    $vendor . PHPUNIT . '/Reorderable.php',
    $vendor . PHPUNIT . '/SelfDescribing.php',
    $vendor . PHPUNIT . '/Test.php',
    $vendor . PHPUNIT . '/TestCase.php',
    $vendor . PHPUNIT . '/MockObject/Runtime/Interface/MockObject.php',
    $vendor . PHPUNIT . '/MockObject/Runtime/Interface/Stub.php',
    $vendor . '/nette/utils/src/SmartObject.php',
    $componentModel . '/src/ComponentModel/ArrayAccess.php',
    $componentModel . '/src/ComponentModel/Component.php',
    $componentModel . '/src/ComponentModel/Container.php',
    $componentModel . '/src/ComponentModel/IComponent.php',
    $componentModel . '/src/ComponentModel/IContainer.php',
    $application . '/src/Application/IPresenter.php',
    $application . '/src/Application/UI/Component.php',
    $application . '/src/Application/UI/Control.php',
    $application . '/src/Application/UI/Presenter.php',
    $application . '/src/Application/UI/Renderable.php',
    $application . '/src/Application/UI/SignalReceiver.php',
    $application . '/src/Application/UI/StatePersistent.php',
    $validator . '/Constraint.php',
    $validator . '/Constraints/Callback.php',
    $validator . '/Constraints/CardScheme.php',
    $validator . '/Constraints/Choice.php',
    $validator . '/Constraints/Email.php',
    $validator . '/Constraints/IsTrue.php',
    $validator . '/Constraints/NotBlank.php',
    $httpKernel . '/CacheWarmer/CacheWarmerInterface.php',
    $httpKernel . '/CacheWarmer/WarmableInterface.php',
];

// empties each function body and drops the comments that are no docblocks
$stripper = new class extends NodeVisitorAbstract {
    public function enterNode(Node $node): ?Node
    {
        if ($node instanceof Node\FunctionLike && ! $node instanceof Node\Expr && $node->getStmts() !== null) {
            $node->stmts = [];
        }
        $docComment = $node->getDocComment();
        $node->setAttribute('comments', $docComment === null ? [] : [$docComment]);
        return $node;
    }
};

$parser = (new ParserFactory())->createForNewestSupportedVersion();
$files = array_map(static function (string $file) use ($parser, $stripper): array {
    $traverser = new NodeTraverser(new NameResolver(), $stripper);
    return $traverser->traverse($parser->parse((string) file_get_contents($file)) ?? []);
}, $files);

$traits = [];
foreach ($files as $stmts) {
    foreach ($stmts as $stmt) {
        foreach ($stmt instanceof Node\Stmt\Namespace_ ? $stmt->stmts : [] as $classLike) {
            if ($classLike instanceof Node\Stmt\Trait_) {
                $traits[$classLike->namespacedName->toLowerString()] = $classLike->stmts;
            }
        }
    }
}

// writes the members of each known trait a class uses into the class
$inliner = new class ($traits) extends NodeVisitorAbstract {
    /**
     * @param array<string, Node\Stmt[]> $traits
     */
    public function __construct(private readonly array $traits)
    {
    }

    public function enterNode(Node $node): ?Node
    {
        if (! $node instanceof Node\Stmt\Class_) {
            return null;
        }
        $stmts = [];
        foreach ($node->stmts as $stmt) {
            if (! $stmt instanceof Node\Stmt\TraitUse || $stmt->adaptations !== []) {
                $stmts[] = $stmt;
                continue;
            }
            $unknown = array_filter($stmt->traits, fn (Node\Name $name): bool => ! isset($this->traits[$name->toLowerString()]));
            if ($unknown !== []) {
                $stmts[] = new Node\Stmt\TraitUse(array_values($unknown));
            }
            foreach ($stmt->traits as $name) {
                array_push($stmts, ...($this->traits[$name->toLowerString()] ?? []));
            }
        }
        $node->stmts = $stmts;
        return $node;
    }
};

// the native interfaces above the classes, whose methods rustor does not know otherwise
const NATIVE_INTERFACES = ['ArrayAccess', 'Countable', 'JsonSerializable'];

$printer = new Standard();
$native = '';
foreach (NATIVE_INTERFACES as $interface) {
    $reflection = new ReflectionClass($interface);
    $methods = array_map(static function (ReflectionMethod $method): string {
        $params = array_map(
            static fn (ReflectionParameter $param): string => trim($param->getType() . ' $' . $param->getName()),
            $method->getParameters()
        );
        $returnType = $method->getTentativeReturnType() ?? $method->getReturnType();
        return sprintf(
            '    public function %s(%s)%s;',
            $method->getName(),
            implode(', ', $params),
            $returnType === null ? '' : ': ' . $returnType
        );
    }, $reflection->getMethods());
    $native .= sprintf("interface %s\n{\n%s\n}\n", $interface, implode("\n", $methods));
}

// a namespace without a name makes the printer brace every namespace, as one file needs
$namespaces = [new Node\Stmt\Namespace_(null, $parser->parse("<?php\n" . $native) ?? [])];
foreach ($files as $stmts) {
    $stmts = (new NodeTraverser($inliner))->traverse($stmts);
    foreach ($stmts as $stmt) {
        if ($stmt instanceof Node\Stmt\Namespace_) {
            $namespaces[] = $stmt;
        }
    }
}
$output = "<?php\n\n// @generated by scripts/generate_vendor_stubs.php, do not edit\n\n" . $printer->prettyPrint($namespaces) . "\n";

file_put_contents(__DIR__ . '/../crates/rustor-types/src/classsignature/stubs.php', $output);
