//! Named groups of rules, exactly Rector's sets, checked by scripts/compare_sets.py. Rules run in the order listed.

use crate::rector::Rule;
use crate::registry::{
    ProjectData, core_rules, dead_code_rules, dead_doc_rules, doctrine_rules, downgrade_rules, pest_rules,
    phpunit_rules, return_type_rules, symfony_rules,
};

/// Rector set `annotations-to-attributes`.
const ANNOTATIONS_TO_ATTRIBUTES: &[&str] = &[
    "ticket-annotation-to-attribute",
    "test-with-annotation-to-attribute",
    "data-provider-annotation-to-attribute",
    "covers-annotation-to-attribute",
    "requires-annotation-to-attribute",
    "depends-annotation-to-attribute",
];

/// Rector set `carbon-composer-based`.
const CARBON_COMPOSER_BASED: &[&str] = &[
    "diff-in-explicit-absolute-int",
    "add-unit-string-arg-to-int",
    "format-localized-to-translated-format",
];

/// Rector set `codeception-composer-based`.
const CODECEPTION_COMPOSER_BASED: &[&str] = &["data-provider-annotation-to-codeception-attribute"];

/// Rector set `code-quality`.
const CODE_QUALITY: &[&str] = &[
    "fix-class-case-sensitivity-var-docblock",
    "combined-assign",
    "new-array-item-concat-assign-to-assign",
    "simplify-empty-array-check",
    "replace-multiple-boolean-not",
    "replace-constant-boolean-not",
    "foreach-to-in-array",
    "repeated-or-equal-to-in-array",
    "repeated-and-not-equal-to-not-in-array",
    "simplify-foreach-to-coalescing",
    "simplify-func-get-args-count",
    "simplify-in-array-values",
    "simplify-array-search",
    "simplify-conditions",
    "simplify-if-not-null-return",
    "simplify-if-return-bool",
    "remove-unnecessary-ternary",
    "remove-unused-method-call-args",
    "simplify-de-morgan-binary",
    "negated-ands-to-positive-ors",
    "simplify-tautology-ternary",
    "ternary-condition-variable-assignment",
    "single-in-array-to-compare",
    "ternary-implode-to-implode",
    "consecutive-null-compare-returns-to-coalesce",
    "use-identical-over-equal-with-same-type",
    "boolean-not-identical-to-not-identical",
    "and-assigns-to-separate-lines",
    "compact-to-variables",
    "is-a-with-string-with-third-argument",
    "strlen-zero-to-identical-empty-string",
    "array-explicit-bool-compare",
    "explicit-nullable-object-instance",
    "throw-with-previous-exception",
    "remove-sole-value-sprintf",
    "explicit-return-null",
    "array-merge-literals-to-array",
    "array-key-exists-ternary-to-coalesce",
    "absolutize-require-and-include-path",
    "change-array-push-to-array-assign",
    "common-not-equal",
    "logical-to-boolean",
    "add-property-visibility",
    "isset-on-property-object-to-property-exists",
    "new-static-to-new-self",
    "variable-const-fetch-to-class-const-fetch",
    "singular-switch-to-if",
    "inline-if-to-explicit-if",
    "simplify-if-nullable-return",
    "inline-array-return-assign",
    "remove-always-else",
    "change-if-else-value-assign-to-early-return",
    "prepared-value-to-early-return",
    "inline-is-a-instance-of",
    "flip-negated-ternary-instanceof",
    "inline-constructor-default-to-property",
    "ternary-empty-array-dim-fetch-to-coalesce",
    "optional-parameters-after-required",
    "simplify-empty-check-on-empty-array",
    "cleanup-unneeded-nullsafe-operator",
    "number-compare-to-max",
    "convert-static-to-self",
    "sort-call-like-named-args",
    "sort-attribute-named-args",
    "safe-declare-strict-types",
    "dirname-dir-concat-to-direct-path",
    "array-filter-preg-match-to-bool",
    "remove-return-from-magic-set",
    "merge-assign-and-coalesce-assign",
];

/// Rector set `coding-style`.
const CODING_STYLE: &[&str] = &[
    "one-use-per-line",
    "alternative-if-to-bracket",
    "complete-missing-if-else-bracket",
    "simplify-quote-escape",
    "class-string-to-class-constant",
    "split-double-assign",
    "make-inherited-method-access-same-as-parent",
    "call-user-func-array-to-variadic",
    "version-compare-to-constant",
    "call-user-func-to-method-call",
    "func-get-args-to-variadic-param",
    "strict-array-search",
    "strict-in-array",
    "use-class-keyword-for-class-name-resolution",
    "split-grouped-properties",
    "split-grouped-class-constants",
    "remove-useless-alias-in-use-statement",
    "canonical-header-name",
];

/// Rector set `configs`.
const CONFIGS: &[&str] = &[
    "merge-service-name-type",
    "service-args-to-service-named-arg",
    "service-set-string-name-to-class-name",
    "service-setters-to-setters-autodiscovery",
    "service-tags-to-defaults-autoconfigure",
    "remove-constructor-autowire-service",
    "from-service-public-to-defaults-public",
];

/// Rector set `datetime-to-carbon`.
const DATETIME_TO_CARBON: &[&str] = &[
    "date-func-call-to-carbon",
    "date-time-instance-to-carbon",
    "date-time-method-call-to-carbon",
    "time-func-call-to-carbon",
];

/// Rector set `dead-code`.
const DEAD_CODE: &[&str] = &[
    "remove-unused-foreach-key",
    "remove-duplicated-array-key",
    "remove-recasting",
    "remove-and-true",
    "remove-self-assign",
    "remove-dead-continue",
    "remove-unused-non-empty-array-before-foreach",
    "remove-overridden-assign-before-if-else",
    "remove-null-property-initialization",
    "remove-default-value-from-assigned-property",
    "remove-construct-return-value",
    "replace-block-to-its-stmts",
    "remove-filter-var-on-exact-type",
    "remove-final-from-const",
    "unwrap-sprintf-one-argument",
    "simplify-bool-identical-true",
    "remove-redundant-readonly-on-readonly-class",
    "remove-typed-property-dead-instance-of",
    "remove-dead-instance-of-assert",
    "ternary-to-boolean-and",
    "remove-useless-ternary",
    "remove-double-assign",
    "remove-double-self-assign",
    "remove-useless-assign-from-property-promotion",
    "remove-concat-autocast",
    "simplify-if-else-with-same-content",
    "remove-next-same-value-condition",
    "direct-return",
    "remove-dead-zero-and-one-operation",
    "remove-magic-method-void-return-tag",
    "remove-useless-param-tag",
    "remove-useless-return-tag",
    "remove-mixed-tags-over-native-type",
    "remove-class-over-scalar-tags",
    "remove-useless-union-return-tag",
    "remove-useless-readonly-tag",
    "remove-non-existing-var-tag",
    "remove-useless-var-tag",
    "remove-null-tags",
    "remove-php-version-check",
    "remove-always-true-if-condition",
    "reduce-always-false-if-or",
    "remove-redundant-type-check",
    "remove-unused-private-class-constant",
    "remove-unused-private-property",
    "remove-unused-closure-use",
    "remove-duplicated-case-in-switch",
    "remove-dead-instance-of",
    "remove-dead-catch",
    "remove-dead-try-catch",
    "remove-dead-if-block",
    "remove-dead-loop",
    "remove-condition-exact-return",
    "remove-dead-statement",
    "remove-parent-call-without-parent",
    "remove-parent-delegating-class-method",
    "remove-dead-condition-above-return",
    "remove-unused-promoted-property",
    "remove-unused-private-method-param",
    "remove-tests-overridden-private-method-param",
    "remove-unused-private-method",
    "remove-unreachable-statement",
    "remove-unused-variable-assign",
    "remove-unused-constructor-param",
    "remove-empty-class-method",
    "remove-argument-from-default-parent-call",
    "narrow-nullable-return-type",
];

/// Rector set `doctrine-code-quality`.
const DOCTRINE_CODE_QUALITY: &[&str] = &[
    "doctrine-correct-default-types-on-entity-property",
    "doctrine-typed-property-from-column-type",
    "doctrine-typed-property-from-to-one-relation-type",
    "doctrine-complete-return-docblock-from-to-many",
    "doctrine-column-type-to-types-constant",
];

/// Rector set `doctrine-composer-based`.
const DOCTRINE_COMPOSER_BASED: &[&str] = &[
    "doctrine-iterate-to-to-iterable",
    "doctrine-replace-lifecycle-event-args",
    "doctrine-set-parameters-array-to-collection",
    "doctrine-cast-expr-to-string",
    "doctrine-criteria-first-result-null-to-zero",
    "doctrine-criteria-ordering-constants-deprecation",
    "doctrine-criteria-order-to-sort-direction",
    "doctrine-extract-array-arg-on-query-builder-select",
    "doctrine-replace-fetch-all-method-call",
    "doctrine-statement-execute-to-execute-query-or-execute-statement",
    "doctrine-migrate-query-builder-reset-query-part",
    "doctrine-query-builder-execute-to-execute-query-or-statement",
    "doctrine-platform-get-name-to-instanceof",
    "doctrine-composite-expression-add-multiple-to-with",
    "doctrine-execute-query-params-to-bind-value",
    "doctrine-pdo-param-type-to-parameter-type",
    "doctrine-add-annotation-to-repository",
    "doctrine-event-subscriber-interface-to-attribute",
    "doctrine-add-get-reference-type",
    "doctrine-arbitrary-join-with-to-on",
    "doctrine-query-builder-sort-direction",
    "doctrine-order-by-attribute-sort-direction",
    "doctrine-remove-null-lock-mode-from-repository-find",
    "doctrine-id-generator-parent-to-interface",
    "doctrine-mapping-type-deprecated-name",
    "doctrine-aggregation-builder-execute-to-get-aggregation",
    "doctrine-use-result-cache-to-enable-result-cache",
    "doctrine-transactional-to-wrap-in-transaction",
    "doctrine-entity-manager-create-to-constructor",
    "doctrine-remove-no-op-configuration-method-call",
    "doctrine-column-default-string-to-default-expression",
    "doctrine-remove-proxy-configuration-method-call",
    "doctrine-split-delete-update-alias-arg",
    "doctrine-mapping-array-access-to-property-fetch",
    "doctrine-typed-expression-to-expression-with-return-type",
    "doctrine-remove-collection-per-class-inheritance-type",
    "doctrine-add-dependent-fixture-interface",
    "doctrine-get-listeners-to-get-all-listeners",
    "doctrine-date-interval-int-to-numeric-string",
    "doctrine-column-type-instance-to-type-name",
    "doctrine-one-to-one-and-index-positional-args-to-named-args",
    "doctrine-remove-nullable-from-primary-key-join-column",
];

/// Rector set `downgrade-php72`.
const DOWNGRADE_PHP72: &[&str] = &[
    "downgrade-object-type-declaration",
    "downgrade-preg-unmatched-as-null-constant",
    "downgrade-stream-isatty",
    "downgrade-json-decode-null-associative-arg",
    "downgrade-php72-json-const",
];

/// Rector set `downgrade-php73`.
const DOWNGRADE_PHP73: &[&str] = &[
    "downgrade-flexible-heredoc-syntax",
    "downgrade-list-reference-assignment",
    "downgrade-trailing-commas-in-function-calls",
    "downgrade-array-key-first-last",
    "set-cookie-options-array-to-arguments",
    "downgrade-is-countable",
    "downgrade-php73-json-const",
    "downgrade-trailing-commas-in-unset",
];

/// Rector set `downgrade-php74`.
const DOWNGRADE_PHP74: &[&str] = &[
    "downgrade-typed-property",
    "arrow-function-to-anonymous-function",
    "downgrade-covariant-return-type",
    "downgrade-contravariant-argument-type",
    "downgrade-null-coalescing-operator",
    "downgrade-numeric-literal-separator",
    "downgrade-strip-tags-call-with-array",
    "downgrade-array-merge-call-without-arguments",
    "downgrade-fread-fwrite-falsy-to-negation",
    "downgrade-previously-implemented-interface",
    "downgrade-reflection-get-type",
    "downgrade-proc-open-array-command-arg",
];

/// Rector set `downgrade-php80`.
const DOWNGRADE_PHP80: &[&str] = &[
    "downgrade-named-argument",
    "downgrade-dereferenceable-operation",
    "downgrade-union-type-typed-property",
    "downgrade-union-type-declaration",
    "downgrade-mixed-type-declaration",
    "downgrade-static-type-declaration",
    "downgrade-abstract-private-method-in-trait",
    "downgrade-property-promotion",
    "downgrade-non-capturing-catches",
    "downgrade-str-contains",
    "downgrade-match-to-switch",
    "downgrade-class-on-object-to-get-class",
    "downgrade-arbitrary-expressions-support",
    "downgrade-nullsafe-to-ternary-operator",
    "downgrade-trailing-commas-in-param-use",
    "downgrade-str-starts-with",
    "downgrade-str-ends-with",
    "downgrade-php-token",
    "downgrade-throw-expr",
    "downgrade-dom-node-child-nodes-foreach",
    "downgrade-php80-resource-return-to-object",
    "downgrade-reflection-get-attributes",
    "downgrade-recursive-directory-iterator-has-children",
    "downgrade-reflection-property-get-default-value",
    "downgrade-reflection-class-get-constants-filter",
    "downgrade-array-filter-nullable-callback",
    "downgrade-number-format-no-fourth-arg",
    "downgrade-string-return-type-on-to-string",
    "downgrade-mixed-type-typed-property",
    "downgrade-remove-return-type-from-clone",
    "downgrade-enum-to-constant-list-class",
    "downgrade-instanceof-stringable",
    "downgrade-substr-falsy",
];

/// Rector set `downgrade-php81`.
const DOWNGRADE_PHP81: &[&str] = &[
    "add-return-type-will-change-attribute",
    "downgrade-finalize-public-class-constant",
    "downgrade-first-class-callable-syntax",
    "downgrade-never-type-declaration",
    "downgrade-pure-intersection-type",
    "downgrade-new-in-initializer",
    "downgrade-php81-resource-return-to-object",
    "downgrade-readonly-property",
    "downgrade-array-spread",
    "downgrade-array-is-list",
    "downgrade-set-accessible-reflection-property",
    "downgrade-enum-to-constant-list-class",
    "downgrade-is-enum",
    "downgrade-octal-number",
    "downgrade-hash-algorithm-xx-hash",
];

/// Rector set `downgrade-php82`.
const DOWNGRADE_PHP82: &[&str] = &[
    "downgrade-readonly-class",
    "downgrade-standalone-null-true-false-return-type",
    "downgrade-iterator-count-to-array",
    "downgrade-union-intersection",
    "downgrade-reflection-method-has-prototype",
    "downgrade-arrow-function-never-return-type",
];

/// Rector set `downgrade-php83`.
const DOWNGRADE_PHP83: &[&str] = &[
    "downgrade-typed-class-const",
    "downgrade-readonly-anonymous-class",
    "downgrade-dynamic-class-const-fetch",
    "downgrade-json-validate",
];

/// Rector set `downgrade-php84`.
const DOWNGRADE_PHP84: &[&str] = &[
    "downgrade-new-method-call-without-parentheses",
    "downgrade-exit-named-argument",
    "downgrade-rounding-mode-enum",
    "downgrade-array-all",
    "downgrade-array-any",
    "downgrade-array-find",
    "downgrade-array-find-key",
    "downgrade-deprecated-attribute",
    "downgrade-final-property",
];

/// Rector set `downgrade-php85`.
const DOWNGRADE_PHP85: &[&str] = &[
    "downgrade-array-first-last",
    "downgrade-final-property-promotion",
    "downgrade-pipe-operator",
    "downgrade-void-cast",
];

/// Rector set `downgrade-php86`.
const DOWNGRADE_PHP86: &[&str] = &["downgrade-partial-function-application", "downgrade-clamp"];

/// Rector set `named-args`.
const NAMED_ARGS: &[&str] = &[
    "add-name-to-null-argument",
    "add-name-to-boolean-argument",
    "sort-call-like-named-args",
    "sort-attribute-named-args",
    "explicit-attribute-named-args",
];

/// Rector set `pest-assert-to-expect`.
const PEST_ASSERT_TO_EXPECT: &[&str] = &["pest-assert-to-expect"];

/// Rector set `pest-code-quality`.
const PEST_CODE_QUALITY: &[&str] = &[
    "pest-to-equal-to-to-be",
    "pest-expect-identical-to-to-be",
    "pest-to-be-to-specific-matcher",
    "pest-expect-type-check-to-matcher",
    "pest-expect-comparison-to-matcher",
    "pest-expect-range-to-between",
    "pest-expect-identical-or-to-be-in",
    "pest-expect-string-function-to-matcher",
    "pest-expect-array-function-to-matcher",
    "pest-expect-count-to-have-count",
    "pest-simplify-bool-expectation",
    "pest-skip-os-family-to-skip-on-os",
    "pest-throws-if-not-to-throws-unless",
    "pest-expect-exception-to-throws",
];

/// Rector set `pest-uses-to-extend`.
const PEST_USES_TO_EXTEND: &[&str] = &["pest-uses-to-pest-extend"];

/// Rector set `pest-composer-based`.
const PEST_COMPOSER_BASED: &[&str] = &[
    "pest-tap-to-defer",
    "pest-expect-object-to-have-method-to-class",
    "pest-theme-to-printer",
    "pest-uses-compact-to-printer-compact",
    "pest-remove-covers-nothing",
];

/// Rector set `php-polyfills`.
const PHP_POLYFILLS: &[&str] = &[
    "array-key-first-last",
    "array-keys-to-key-first-last",
    "is-countable",
    "get-debug-type",
    "strpos-to-str-starts-with",
    "substr-to-str-ends-with",
    "strpos-to-str-contains",
    "mb-strpos-to-str-contains",
    "json-validate",
    "foreach-to-array-all",
    "foreach-to-array-any",
    "foreach-to-array-find",
    "foreach-to-array-find-key",
];

/// Rector set `php-version-based`.
const PHP_VERSION_BASED: &[&str] = &[
    "add-property-visibility",
    "continue-to-break-in-switch",
    "add-method-visibility",
    "ternary-to-elvis",
    "dirname-file-constant-to-dir-constant",
    "http-vars-to-superglobals",
    "array-long-to-short",
    "remove-call-time-pass-by-reference",
    "remove-zero-break-continue",
    "class-string-to-class-constant",
    "magic-class-constant-to-self-class",
    "preg-replace-e-modifier-to-callback",
    "get-called-class-to-self-class",
    "get-called-class-to-static-class",
    "static-to-self-on-final-class",
    "pow-to-exp",
    "php4-constructor-to-construct",
    "isset-array-dim-ternary-to-null-coalesce",
    "isset-variable-ternary-to-null-coalesce",
    "random-function",
    "exception-handler-param-to-throwable",
    "multi-dirname",
    "list-split-string",
    "empty-list",
    "call-user-method-to-call-user-func",
    "ereg-to-preg",
    "reduce-multiple-default-switch",
    "ternary-to-spaceship",
    "wrap-variable-variable-name-in-curly-braces",
    "if-to-spaceship",
    "this-call-on-static-method-to-static-call",
    "break-not-in-loop-or-switch-to-return",
    "mktime-without-args-to-time",
    "if-isset-to-coalescing",
    "is-iterable",
    "merge-identical-catch-blocks",
    "empty-string-to-array-for-append",
    "remove-unused-method-call-args",
    "binary-op-between-number-and-string",
    "list-long-to-short",
    "get-class-on-null",
    "parse-str-with-result-argument",
    "strings-assert-naked",
    "create-function-to-anonymous-function",
    "stringify-define",
    "while-each-to-foreach",
    "list-each-to-key-current",
    "each-assign-to-key-current",
    "unset-cast-to-null",
    "stringify-str-needles",
    "regex-dash-escape",
    "set-cookie-options",
    "is-countable",
    "array-key-first-last",
    "array-keys-to-key-first-last",
    "sensitive-define",
    "sensitive-constant-name",
    "array-key-exists-on-property-to-property-exists",
    "filter-var-to-add-slashes",
    "reflection-export-to-string-cast",
    "mb-strrpos-encoding-argument-position",
    "null-coalesce-to-coalesce-assign",
    "if-to-null-coalescing-assign",
    "restore-default-null-to-nullable-property",
    "curly-offset-to-square-bracket",
    "money-format-to-number-format",
    "parenthesize-nested-ternary",
    "restore-include-path-to-ini-restore",
    "hebrevc-to-nl2br-hebrev",
    "strpos-to-str-contains",
    "strpos-to-str-starts-with",
    "substr-to-str-ends-with",
    "stringable-for-to-string",
    "get-class-to-class-constant",
    "get-debug-type",
    "ternary-to-nullsafe",
    "remove-unused-variable-in-catch",
    "constructor-property-promotion",
    "switch-to-match",
    "remove-parent-call-without-parent",
    "set-state-to-static",
    "final-private-to-private",
    "add-param-from-parent-method",
    "this-class-to-static-class",
    "consistent-implode",
    "optional-parameters-after-required",
    "version-compare-func-call-argument",
    "get-headers-argument-format",
    "add-function-never-return-type",
    "add-private-method-never-return-type",
    "add-public-protected-method-never-return-type",
    "myclabs-class-to-enum",
    "myclabs-method-call-to-enum-const",
    "myclabs-constructor-call-to-enum-from",
    "add-readonly-private-property",
    "spatie-enum-class-to-enum",
    "spatie-enum-method-call-to-enum-const",
    "null-to-strict-int-preg-split-limit-arg",
    "array-to-first-class-callable",
    "arrow-function-to-first-class-callable",
    "closure-to-first-class-callable",
    "closure-from-callable-to-first-class-callable",
    "string-callable-to-first-class-callable",
    "remove-reflection-set-accessible",
    "readonly-class",
    "utf8-decode-encode-to-mb-convert-encoding",
    "filesystem-iterator-skip-dots",
    "dollar-curly-to-curly-dollar",
    "add-type-to-const",
    "combine-host-port-ldap-uri",
    "get-class-without-args-to-self-class",
    "readonly-anonymous-class",
    "constant-to-dynamic-class-const-fetch",
    "json-validate",
    "explicit-nullable-param-type",
    "rounding-mode-enum",
    "add-csv-escape-argument",
    "foreach-to-array-find",
    "foreach-to-array-find-key",
    "foreach-to-array-all",
    "foreach-to-array-any",
    "array-first-last",
    "remove-finfo-buffer-context-arg",
    "null-debug-info-return",
    "colon-after-switch-case",
    "array-key-exists-null-to-empty-string",
    "null-array-offset-to-empty-string",
    "chr-arg-modulo",
    "sleep-to-serialize",
    "ord-single-byte",
    "wakeup-to-unserialize",
    "backticks-to-shell-exec",
    "add-override-attribute-to-overridden-properties",
    "min-max-to-clamp",
    "constructor-readonly-assign-to-default",
];

/// Rector set `php52`.
const PHP52: &[&str] = &["add-property-visibility", "continue-to-break-in-switch"];

/// Rector set `php53`.
const PHP53: &[&str] = &[
    "add-method-visibility",
    "ternary-to-elvis",
    "dirname-file-constant-to-dir-constant",
    "http-vars-to-superglobals",
];

/// Rector set `php54`.
const PHP54: &[&str] = &[
    "array-long-to-short",
    "remove-call-time-pass-by-reference",
    "remove-zero-break-continue",
];

/// Rector set `php55`.
const PHP55: &[&str] = &[
    "class-string-to-class-constant",
    "magic-class-constant-to-self-class",
    "preg-replace-e-modifier-to-callback",
    "get-called-class-to-self-class",
    "get-called-class-to-static-class",
    "static-to-self-on-final-class",
];

/// Rector set `php56`.
const PHP56: &[&str] = &["pow-to-exp"];

/// Rector set `php70`.
const PHP70: &[&str] = &[
    "php4-constructor-to-construct",
    "isset-array-dim-ternary-to-null-coalesce",
    "isset-variable-ternary-to-null-coalesce",
    "random-function",
    "exception-handler-param-to-throwable",
    "multi-dirname",
    "list-split-string",
    "empty-list",
    "call-user-method-to-call-user-func",
    "ereg-to-preg",
    "reduce-multiple-default-switch",
    "ternary-to-spaceship",
    "wrap-variable-variable-name-in-curly-braces",
    "if-to-spaceship",
    "this-call-on-static-method-to-static-call",
    "break-not-in-loop-or-switch-to-return",
    "mktime-without-args-to-time",
    "if-isset-to-coalescing",
];

/// Rector set `php71`.
const PHP71: &[&str] = &[
    "is-iterable",
    "merge-identical-catch-blocks",
    "empty-string-to-array-for-append",
    "remove-unused-method-call-args",
    "binary-op-between-number-and-string",
    "list-long-to-short",
];

/// Rector set `php72`.
const PHP72: &[&str] = &[
    "get-class-on-null",
    "parse-str-with-result-argument",
    "strings-assert-naked",
    "create-function-to-anonymous-function",
    "stringify-define",
    "while-each-to-foreach",
    "list-each-to-key-current",
    "each-assign-to-key-current",
    "unset-cast-to-null",
];

/// Rector set `php73`.
const PHP73: &[&str] = &[
    "stringify-str-needles",
    "regex-dash-escape",
    "set-cookie-options",
    "is-countable",
    "array-key-first-last",
    "array-keys-to-key-first-last",
    "sensitive-define",
    "sensitive-constant-name",
];

/// Rector set `php74`.
const PHP74: &[&str] = &[
    "array-key-exists-on-property-to-property-exists",
    "filter-var-to-add-slashes",
    "reflection-export-to-string-cast",
    "mb-strrpos-encoding-argument-position",
    "null-coalesce-to-coalesce-assign",
    "if-to-null-coalescing-assign",
    "restore-default-null-to-nullable-property",
    "curly-offset-to-square-bracket",
    "money-format-to-number-format",
    "parenthesize-nested-ternary",
    "restore-include-path-to-ini-restore",
    "hebrevc-to-nl2br-hebrev",
];

/// Rector set `php80`.
const PHP80: &[&str] = &[
    "strpos-to-str-contains",
    "strpos-to-str-starts-with",
    "substr-to-str-ends-with",
    "stringable-for-to-string",
    "get-class-to-class-constant",
    "get-debug-type",
    "ternary-to-nullsafe",
    "remove-unused-variable-in-catch",
    "constructor-property-promotion",
    "switch-to-match",
    "remove-parent-call-without-parent",
    "set-state-to-static",
    "final-private-to-private",
    "add-param-from-parent-method",
    "this-class-to-static-class",
    "consistent-implode",
    "optional-parameters-after-required",
    "version-compare-func-call-argument",
    "get-headers-argument-format",
];

/// Rector set `php81`.
const PHP81: &[&str] = &[
    "add-function-never-return-type",
    "add-private-method-never-return-type",
    "add-public-protected-method-never-return-type",
    "myclabs-class-to-enum",
    "myclabs-method-call-to-enum-const",
    "myclabs-constructor-call-to-enum-from",
    "add-readonly-private-property",
    "spatie-enum-class-to-enum",
    "spatie-enum-method-call-to-enum-const",
    "null-to-strict-int-preg-split-limit-arg",
    "array-to-first-class-callable",
    "arrow-function-to-first-class-callable",
    "closure-to-first-class-callable",
    "closure-from-callable-to-first-class-callable",
    "string-callable-to-first-class-callable",
    "remove-reflection-set-accessible",
];

/// Rector set `php82`.
const PHP82: &[&str] = &[
    "readonly-class",
    "utf8-decode-encode-to-mb-convert-encoding",
    "filesystem-iterator-skip-dots",
    "dollar-curly-to-curly-dollar",
];

/// Rector set `php83`.
const PHP83: &[&str] = &[
    "add-type-to-const",
    "combine-host-port-ldap-uri",
    "get-class-without-args-to-self-class",
    "readonly-anonymous-class",
    "constant-to-dynamic-class-const-fetch",
    "json-validate",
];

/// Rector set `php84`.
const PHP84: &[&str] = &[
    "explicit-nullable-param-type",
    "rounding-mode-enum",
    "add-csv-escape-argument",
    "foreach-to-array-find",
    "foreach-to-array-find-key",
    "foreach-to-array-all",
    "foreach-to-array-any",
];

/// Rector set `php85`.
const PHP85: &[&str] = &[
    "array-first-last",
    "remove-finfo-buffer-context-arg",
    "null-debug-info-return",
    "colon-after-switch-case",
    "array-key-exists-null-to-empty-string",
    "null-array-offset-to-empty-string",
    "chr-arg-modulo",
    "sleep-to-serialize",
    "ord-single-byte",
    "wakeup-to-unserialize",
    "backticks-to-shell-exec",
    "add-override-attribute-to-overridden-properties",
];

/// Rector set `php86`.
const PHP86: &[&str] = &["min-max-to-clamp", "constructor-readonly-assign-to-default"];

/// Rector set `phpunit-code-quality`.
const PHPUNIT_CODE_QUALITY: &[&str] = &[
    "construct-class-method-to-set-up-test-case",
    "assert-same-true-false-to-assert-true-false",
    "match-assert-same-expected-type",
    "assert-equals-to-same",
    "prefer-phpunit-this-call",
    "remove-empty-test-method",
    "replace-test-annotation-with-prefixed-function",
    "test-with-to-data-provider",
    "data-provider-array-items-newlined",
    "flip-assert",
    "narrow-identical-with-consecutive",
    "narrow-single-will-return-callback",
    "will-return-callback-fallback-to-return-false",
    "single-with-consecutive-to-with",
    "type-will-return-callable-arrow-function",
    "void-method-with-callback-to-will-return-callback",
    "add-param-type-from-depends",
    "add-return-type-to-depended",
    "scalar-argument-to-expected-param-type",
    "add-method-mock-object-return-type",
    "add-mock-object-property-type",
    "narrow-unused-set-up-defined-property",
    "assert-compare-on-countable-with-method-to-assert-count",
    "assert-comparison-to-specific-method",
    "assert-not-operator",
    "assert-true-false-to-specific-method",
    "assert-same-bool-null-to-specific-method",
    "assert-false-strpos-to-contains",
    "assert-isset-to-specific-method",
    "assert-instance-of-comparison",
    "assert-func-call-to-phpunit-assert",
    "simplify-foreach-instance-of",
    "use-specific-will-method",
    "use-specific-with-method",
    "assert-empty-nullable-object-to-assert-instanceof",
    "add-instanceof-assert-for-nullable-instance",
    "add-instanceof-assert-for-nullable-argument",
    "assert-array-casted-object-to-assert-same",
    "remove-expect-any-from-mock",
    "single-mock-property-type",
    "callback-single-assert-to-simpler",
    "simpler-with-is-instance-of",
    "direct-instance-over-mock-arg",
    "create-stub-over-create-mock-arg",
    "expression-create-mock-to-create-stub",
    "property-create-mock-to-create-stub",
    "mock-object-var-to-stub",
    "add-stub-intersection-var-to-stub-property",
    "inline-stub-property-to-create-stub-method-call",
    "finalize-test-case-class",
    "declare-strict-types-tests",
    "with-callback-identical-to-standalone-asserts",
    "merge-with-callable-and-will-return",
    "get-mock-builder-to-create-mock",
    "replace-at-method-with-desired-matcher",
    "bare-create-mock-assign-to-direct-use",
    "change-mock-object-return-union-to-intersection",
    "decorate-will-return-map-with-expects-mock",
    "remove-extra-data-provider-items",
    "remove-never-used-mock-property",
    "remove-standalone-create-mock",
    "no-setup-with-parent-call-override",
];

/// Rector set `phpunit-composer-based`.
const PHPUNIT_COMPOSER_BASED: &[&str] = &[
    "ticket-annotation-to-attribute",
    "test-with-annotation-to-attribute",
    "data-provider-annotation-to-attribute",
    "covers-annotation-to-attribute",
    "requires-annotation-to-attribute",
    "depends-annotation-to-attribute",
    "create-stub-over-create-mock-arg",
    "create-stub-in-coalesce-arg",
    "expression-create-mock-to-create-stub",
    "property-create-mock-to-create-stub",
    "mock-object-var-to-stub",
    "add-intersection-var-to-mock-object-property",
    "add-stub-intersection-var-to-stub-property",
    "remove-expect-any-from-mock",
    "mock-object-arg-create-stub-to-create-mock",
    "create-stub-with-expects-to-create-mock",
    "expects-param-to-mock-object",
    "add-intersection-param-to-mock-object-param",
    "non-static-closure-for-invocation-matcher",
    "assert-contains-only-method-call",
    "assert-is-type-method-call",
    "is-type-string-to-native-type-enum",
    "covers-class-on-trait-to-covers-trait",
    "get-mock-for-abstract-class-to-get-mock",
    "remove-override-final-construct-test-case",
    "disable-argument-count-validation-for-shared-data-provider",
    "any-matcher-to-new-any-invoked-count",
    "allow-mock-objects-where-parent-class",
    "allow-mock-objects-for-data-provider",
    "add-expects-to-with-call",
    "exception-annotation-to-expect-exception",
    "delegate-exception-arguments",
    "get-mock-to-create-mock",
    "get-mock-builder-to-create-mock",
    "add-does-not-perform-assertion-to-non-asserting-test",
    "remove-data-provider-test-prefix",
    "scenario-to-test-annotation",
    "specific-assert-internal-type",
    "specific-assert-contains",
    "assert-equals-parameter-to-specific-methods-type",
    "explicit-php-error-api",
    "test-listener-to-hooks",
    "specific-assert-contains-without-identity",
    "assert-regexp",
    "static-data-provider-class-method",
    "public-data-provider-class-method",
    "add-prophecy-trait",
    "with-consecutive",
    "remove-set-methods-method-call",
    "property-exists-without-assert",
    "parent-test-class-constructor",
    "rename-private-method-taken-by-test-case",
    "named-argument-for-data-provider",
];

/// Rector set `phpunit-mock-to-stub`.
const PHPUNIT_MOCK_TO_STUB: &[&str] = &[
    "create-stub-over-create-mock-arg",
    "create-stub-in-coalesce-arg",
    "expression-create-mock-to-create-stub",
    "property-create-mock-to-create-stub",
    "mock-object-var-to-stub",
    "add-intersection-var-to-mock-object-property",
    "add-stub-intersection-var-to-stub-property",
    "mock-object-arg-create-stub-to-create-mock",
    "add-intersection-param-to-mock-object-param",
];

/// Rector set `phpunit-narrow-asserts`.
const PHPUNIT_NARROW_ASSERTS: &[&str] = &[
    "assert-compare-on-countable-with-method-to-assert-count",
    "assert-comparison-to-specific-method",
    "assert-not-operator",
    "assert-true-false-to-specific-method",
    "assert-same-bool-null-to-specific-method",
    "assert-false-strpos-to-contains",
    "assert-isset-to-specific-method",
    "assert-instance-of-comparison",
    "assert-empty-nullable-object-to-assert-instanceof",
    "assert-equals-to-same",
    "assert-same-true-false-to-assert-true-false",
    "match-assert-same-expected-type",
    "assert-array-casted-object-to-assert-same",
];

/// Rector set `privatization`.
const PRIVATIZATION: &[&str] = &[
    "getter-call-to-property-fetch",
    "privatize-final-class-protected-properties",
    "privatize-final-class-protected-methods",
    "privatize-final-class-protected-constants",
];

/// Rector set `rector-preset`.
const RECTOR_PRESET: &[&str] = &[
    "finalize-test-case-class",
    "add-rector-refactor-param-tag",
    "remove-refactor-duplicated-node-instance-check",
    "add-see-test-annotation",
];

/// Rector set `symfony-code-quality`.
const SYMFONY_CODE_QUALITY: &[&str] = &[
    "event-listener-to-event-subscriber",
    "response-return-type-controller-action",
    "event-subscriber-method-return-void",
    "response-status-code",
    "canonical-response-header-name",
    "remove-unused-request-param",
    "param-type-from-route-required-regex",
    "load-validator-metadata-to-attribute",
    "assert-same-response-code-with-debug-contents",
    "string-cast-debug-response",
];

/// Rector set `symfony-composer-based`.
const SYMFONY_COMPOSER_BASED: &[&str] = &[
    "max-length-symfony-form-option-to-attr",
    "add-violation-to-build-violation",
    "symfony-get-request",
    "redirect-to-route",
    "change-collection-type-option-name-from-type-to-entry-type",
    "get-to-constructor-injection",
    "url-generator-reference-type",
    "symfony-parse-file",
    "change-string-collection-option-to-constant",
    "form-type-get-parent",
    "symfony-option-name",
    "read-only-option-to-attribute",
    "string-form-type-to-class",
    "form-type-instance-to-class-const",
    "yaml-flags-to-constant",
    "console-exception-to-error-event-constant",
    "container-get-name-to-type-in-tests",
    "merge-method-annotation-to-route-annotation",
    "remove-service-from-sensio-route",
    "replace-sensio-route-annotation-with-symfony",
    "symfony-container-builder-compile-env-argument",
    "symfony-form-is-valid",
    "symfony-constraint-url-option",
    "symfony-var-dumper-test-trait-method-args",
    "symfony-root-node-tree-builder",
    "symfony-get-extended-types-return-array",
    "symfony-string-to-array-argument-process",
    "cookie-constructor-defaults",
    "cookie-same-site-constant",
    "symfony-event-dispatcher-parent-construct",
    "symfony-make-dispatch-first-argument-event",
    "symfony-convert-render-template-short-notation-to-bundle-syntax",
    "symfony-get-currency-bundle-method-calls-to-intl",
    "symfony-twig-bundle-filesystem-loader-to-twig",
    "symfony-console-execute-return-int",
    "symfony-authorization-checker-is-granted-extractor",
    "symfony-web-link-string-relations-to-constants",
    "command-constant-return-code",
    "route-collection-builder-to-routing-configurator",
    "logout-handler-to-logout-event-subscriber",
    "logout-success-handler-to-logout-event-subscriber",
    "previous-admin-role-to-is-impersonator",
    "response-create-to-new",
    "parameter-bag-typed-get-method-call",
    "definition-alias-set-private-to-set-public",
    "form-builder-set-data-mapper",
    "property-path-mapper-to-data-mapper",
    "binary-file-response-create-to-new-instance",
    "property-accessor-creation-boolean-to-flags",
    "reflection-extractor-enable-magic-call-extractor",
    "email-mode-to-constant",
    "ip-version-to-constant",
    "load-validator-metadata-to-attribute",
    "validator-builder-enable-annotation-mapping",
    "kernel-test-case-container-property-deprecation",
    "request-is-main",
    "event-subscriber-to-attribute",
    "container-interface-service-to-service-container",
    "get-helper-controller-to-service",
    "command-configure-to-attribute",
    "command-property-to-attribute",
    "route-requirement-string-to-constant",
    "magic-closure-twig-extension-to-native-methods",
    "error-names-property-to-constant",
    "param-converter-attribute-to-map-entity-attribute",
    "argument-value-resolver-to-value-resolver",
    "message-handler-interface-to-attribute",
    "message-subscriber-interface-to-attribute",
    "security-attribute-to-is-granted-attribute",
    "single-condition-security-attribute-to-is-granted",
    "split-and-security-attribute-to-is-granted",
    "signalable-command-interface-return-type",
    "param-and-env-attribute",
    "enable-validation-attributes",
    "get-nested-exceptions-to-get-wrapped-exceptions",
    "cacheable-supports-method-to-get-supported-types",
    "add-get-supported-types-to-normalizer",
    "import-map-config-reader-split-to-import-map-entry",
    "tagged-locator-to-autowire-locator",
    "add-default-protocol-to-url-type",
    "lint-null-names-to-ignore-unknown-variables-flag",
    "remove-annotated-classes-to-compile",
    "add-require-tld-to-url-constraint",
    "push-request-to-request-stack-constructor",
    "remove-remember-me-token-secret-argument",
    "remove-csv-encoder-escape-char",
    "command-default-name-to-as-command-attribute",
    "command-help-to-attribute",
    "command-set-code-closure-types",
    "add-vote-argument-to-vote-on-attribute",
    "authorization-checker-to-access-decision-manager-in-voter",
    "constraint-options-to-named-arguments",
    "nested-options-set-default-to-set-options",
    "narrow-rate-limiter-factory-autowiring-type",
    "remove-browser-use-html5-parser-call",
    "application-add-to-add-command",
    "remove-crawler-use-html5-parser-argument",
    "masterminds-parser-to-native-parser",
    "route-attribute-getter-to-property",
    "remove-persistent-token-user-class-argument",
    "remove-remember-me-details-user-fqcn-argument",
    "remove-remember-me-details-subclass-user-fqcn-param",
    "serializer-attribute-getter-to-property",
    "translatable-message-string-cast-to-get-message",
    "group-sequence-value-key-to-list",
    "choice-list-to-choices-named-argument",
    "remove-erase-credentials",
    "rename-copy-on-windows-option-to-follow-symlinks",
    "request-bag-property-assign-to-replace",
    "remove-erase-credentials-from-authenticator-manager",
    "add-format-argument-to-ulid-is-valid",
    "constraint-validator-validate-to-validate-in-context",
    "schedule-with-to-add",
    "remove-schedule-dispatcher-argument",
    "remove-firewall-listener-dispatcher-argument",
    "remove-firewall-dispatcher-argument",
    "narrow-event-dispatcher-autowiring-type",
    "narrow-json-streamer-autowiring-type",
    "route-loader-interface-to-attribute",
    "redispatch-message-to-transport-names-stamp",
    "remove-signing-serializer-message-types-argument",
    "empty-base-path-to-root",
    "add-admin-recipients-provider-interface",
    "get-filters-and-functions-to-as-twig-attribute",
];

/// Rector set `symfony-constructor-injection`.
const SYMFONY_CONSTRUCTOR_INJECTION: &[&str] = &[
    "controller-get-by-type-to-constructor-injection",
    "command-get-by-type-to-constructor-injection",
    "get-by-symfony-string-to-constructor-injection",
    "container-get-name-to-type-in-tests",
    "get-to-constructor-injection",
];

/// Rector set `twig-composer-based`.
const TWIG_COMPOSER_BASED: &[&str] = &["twig-simple-function-and-filter"];

/// Rector set `type-declaration`.
const TYPE_DECLARATION: &[&str] = &[
    "add-closure-void-return-type",
    "add-function-void-return-type",
    "add-tests-void-return-type-where-no-return",
    "add-public-method-void-return-type",
    "add-data-provider-iterator-return-type",
    // Rector types a callback's parameters on the call before its arrow function's return on the child
    "add-array-callback-closure-param-type",
    "add-arrow-function-return-type",
    "add-private-method-bool-return-type",
    "add-public-protected-method-bool-return-type",
    "add-private-method-array-variable-return-type",
    "add-public-protected-method-array-variable-return-type",
    "add-private-method-constant-return-type",
    "add-public-protected-method-constant-return-type",
    "add-private-method-string-return-type",
    "add-public-protected-method-string-return-type",
    "add-private-method-int-float-return-type",
    "add-public-protected-method-int-float-return-type",
    "add-method-native-bool-call-return-type",
    "add-try-catch-bool-return-type",
    "add-method-strict-string-return-type",
    "add-method-strict-numeric-return-type",
    "add-function-ternary-return-type",
    "add-private-method-ternary-return-type",
    "add-public-protected-method-ternary-return-type",
    "add-private-method-array-literal-return-type",
    "add-public-protected-method-array-literal-return-type",
    "add-function-array-literal-return-type",
    "response-return-type-controller-action",
    "add-function-exact-class-return-type",
    "add-private-method-exact-class-return-type",
    "add-public-protected-method-exact-class-return-type",
    "add-private-method-cast-return-type",
    "add-public-protected-method-cast-return-type",
    "add-method-symfony-serializer-return-type",
    "add-private-method-void-return-type",
    "add-protected-method-void-return-type",
    "add-private-method-property-return-type",
    "add-public-protected-method-property-return-type",
    "add-method-nullable-return-type",
    "add-private-property-constructor-type",
    "add-param-type-spl-fixed-array",
    "add-generator-return-type",
    "add-data-provider-param-type",
    "add-private-property-setup-type",
    "add-method-native-call-return-type",
    "add-function-call-return-type",
    "add-private-method-call-return-type",
    "add-public-protected-method-call-return-type",
    "add-doctrine-repository-return-type",
    "add-magic-method-param-type",
    "add-private-method-array-param-type",
    "add-private-method-bool-param-type",
    "add-private-method-exact-class-param-type",
    "add-private-method-inferred-array-param-type",
    "add-private-method-inferred-bool-param-type",
    "add-private-method-inferred-int-float-param-type",
    "add-private-method-inferred-object-param-type",
    "add-private-method-inferred-string-param-type",
    "add-private-method-int-float-param-type",
    "add-private-method-string-param-type",
    "narrow-object-return-type",
    "add-union-return-type",
    "add-closure-never-return-type",
    "add-closure-return-type",
    "add-array-callback-dim-fetch-param-type",
    "add-private-method-param-return-type",
    "add-public-protected-method-param-return-type",
    "add-method-property-param-type",
    "widen-datetime-property-type",
    "add-private-property-type",
    "add-private-property-container-get-type",
    "add-private-property-get-repository-type",
    "add-return-type-from-parent-method",
    "add-method-fluent-return-type",
    "add-function-never-return-type",
    "add-private-method-never-return-type",
    "add-public-protected-method-never-return-type",
    "add-jms-object-property-type",
    "add-jms-scalar-property-type",
    "add-closure-variable-call-param-type",
    "add-private-method-dim-fetch-array-param-type",
    "add-private-method-dim-fetch-key-param-type",
    "add-private-property-docblock-setup-type",
    "add-closure-iterable-method-call-param-type",
    "add-behat-context-static-property-type",
    "narrow-array-callback-nullable-param-type",
    "own-class-type-to-self",
    "add-method-get-repository-return-type",
    "own-class-name-to-self",
];

/// Rector set `type-declaration-docblocks`.
const TYPE_DECLARATION_DOCBLOCKS: &[&str] = &[
    "add-var-array-doc-from-property-default",
    "add-param-array-tag-from-dim-fetch",
    "add-param-array-doc-from-local-calls",
    "add-param-array-tag-from-reference-assign",
    "add-array-param-tag-from-callback",
    "add-return-array-tag-for-common-object",
    "add-scalar-array-return-tag-from-assigns",
    "add-array-return-tag-from-direct-array",
    "add-return-array-tag-from-dim-assigned-object",
    "add-return-array-tag-for-json-decode",
    "merge-phpstan-doc-tag-into-native",
    "add-var-array-doc-from-constructor-param",
    "add-var-array-doc-from-getter-return",
    "add-var-array-doc-from-dim-fetch-assign",
    "add-getter-array-return-tag-from-property-var",
    "narrow-array-collection-union-return-tag",
    "narrow-bool-return-tag",
];

/// Rector set `typed-collections`.
const TYPED_COLLECTIONS: &[&str] = &[
    "doctrine-initialize-collection-in-constructor",
    "doctrine-remove-null-from-instantiated-array-collection-property",
    "doctrine-remove-new-array-collection-outside-constructor",
    "doctrine-remove-coalesce-assign-on-collection",
    "doctrine-remove-if-instanceof-collection",
    "doctrine-remove-is-array-on-collection",
    "doctrine-remove-if-collection-identical-to-null",
    "doctrine-array-dim-fetch-assign-to-add-collection-call",
    "doctrine-array-offset-set-to-set-collection-call",
    "doctrine-array-map-on-collection-to-array",
    "doctrine-array-merge-on-collection-to-array",
    "doctrine-current-on-collection-to-array",
    "doctrine-empty-on-collection-to-is-empty-call",
    "doctrine-in-array-on-collection-to-contains-call",
    "doctrine-collection-getter-native-type",
    "doctrine-collection-setter-param-native-type",
    "doctrine-collection-param-type-setter-to-collection-property",
    "doctrine-typed-property-from-to-many-relation-type",
    "doctrine-remove-null-from-nullable-collection-type",
    "doctrine-narrow-array-collection-to-collection",
    "doctrine-complete-param-docblock-from-setter-to-collection",
    "doctrine-narrow-param-union-to-collection",
    "doctrine-narrow-property-union-to-collection",
    "doctrine-narrow-return-union-to-collection",
    "doctrine-complete-return-docblock-from-to-many",
    "doctrine-return-collection-docblock",
    "doctrine-return-array-to-new-array-collection",
    "doctrine-set-array-to-new-collection",
    "doctrine-remove-new-array-collection-wrap",
    "doctrine-remove-nullsafe-on-collection",
    "doctrine-remove-useless-is-empty-assign",
    "doctrine-remove-assert-not-null-on-collection",
    "doctrine-assert-null-on-collection-to-assert-empty",
    "doctrine-assert-same-count-on-collection-to-assert-count",
];

/// Rector set `typed-collections-docblocks`.
const TYPED_COLLECTIONS_DOCBLOCKS: &[&str] = &[
    "doctrine-collection-docblock-generic-type",
    "doctrine-default-collection-key",
    "doctrine-complete-property-docblock-from-to-many",
];

pub const SETS: &[(&str, &[&str])] = &[
    ("annotations-to-attributes", ANNOTATIONS_TO_ATTRIBUTES),
    ("carbon-composer-based", CARBON_COMPOSER_BASED),
    ("code-quality", CODE_QUALITY),
    ("codeception-composer-based", CODECEPTION_COMPOSER_BASED),
    ("coding-style", CODING_STYLE),
    ("configs", CONFIGS),
    ("datetime-to-carbon", DATETIME_TO_CARBON),
    ("dead-code", DEAD_CODE),
    ("doctrine-code-quality", DOCTRINE_CODE_QUALITY),
    ("doctrine-composer-based", DOCTRINE_COMPOSER_BASED),
    ("downgrade-php72", DOWNGRADE_PHP72),
    ("downgrade-php73", DOWNGRADE_PHP73),
    ("downgrade-php74", DOWNGRADE_PHP74),
    ("downgrade-php80", DOWNGRADE_PHP80),
    ("downgrade-php81", DOWNGRADE_PHP81),
    ("downgrade-php82", DOWNGRADE_PHP82),
    ("downgrade-php83", DOWNGRADE_PHP83),
    ("downgrade-php84", DOWNGRADE_PHP84),
    ("downgrade-php85", DOWNGRADE_PHP85),
    ("downgrade-php86", DOWNGRADE_PHP86),
    ("named-args", NAMED_ARGS),
    ("pest-assert-to-expect", PEST_ASSERT_TO_EXPECT),
    ("pest-code-quality", PEST_CODE_QUALITY),
    ("pest-composer-based", PEST_COMPOSER_BASED),
    ("pest-uses-to-extend", PEST_USES_TO_EXTEND),
    ("php-polyfills", PHP_POLYFILLS),
    ("php-version-based", PHP_VERSION_BASED),
    ("php52", PHP52),
    ("php53", PHP53),
    ("php54", PHP54),
    ("php55", PHP55),
    ("php56", PHP56),
    ("php70", PHP70),
    ("php71", PHP71),
    ("php72", PHP72),
    ("php73", PHP73),
    ("php74", PHP74),
    ("php80", PHP80),
    ("php81", PHP81),
    ("php82", PHP82),
    ("php83", PHP83),
    ("php84", PHP84),
    ("php85", PHP85),
    ("php86", PHP86),
    ("phpunit-code-quality", PHPUNIT_CODE_QUALITY),
    ("phpunit-composer-based", PHPUNIT_COMPOSER_BASED),
    ("phpunit-mock-to-stub", PHPUNIT_MOCK_TO_STUB),
    ("phpunit-narrow-asserts", PHPUNIT_NARROW_ASSERTS),
    ("privatization", PRIVATIZATION),
    ("rector-preset", RECTOR_PRESET),
    ("symfony-code-quality", SYMFONY_CODE_QUALITY),
    ("symfony-composer-based", SYMFONY_COMPOSER_BASED),
    ("symfony-constructor-injection", SYMFONY_CONSTRUCTOR_INJECTION),
    ("twig-composer-based", TWIG_COMPOSER_BASED),
    ("type-declaration", TYPE_DECLARATION),
    ("type-declaration-docblocks", TYPE_DECLARATION_DOCBLOCKS),
    ("typed-collections", TYPED_COLLECTIONS),
    ("typed-collections-docblocks", TYPED_COLLECTIONS_DOCBLOCKS),
];

/// Every rule rustor has.
pub fn all_rules(data: &ProjectData) -> Vec<Box<dyn Rule>> {
    phpunit_rules(data)
        .into_iter()
        .chain(return_type_rules(data))
        .chain(dead_code_rules(data))
        .chain(doctrine_rules(data))
        .chain(pest_rules(data))
        .chain(symfony_rules(data))
        .chain(downgrade_rules(data))
        .chain(dead_doc_rules(data))
        .chain(core_rules(data))
        .collect()
}

/// The rules of the named sets in set order, then the single rules in the given order, each rule once. A configured
/// rule runs in place of the same rule without configuration.
pub fn rules(
    set_names: &[String],
    rule_names: &[String],
    configured: Vec<Box<dyn Rule>>,
    data: &ProjectData,
) -> Result<Vec<Box<dyn Rule>>, String> {
    let configured_names: Vec<&str> = configured.iter().map(|rule| rule.name()).collect();
    let mut available: Vec<Option<Box<dyn Rule>>> = all_rules(data)
        .into_iter()
        .filter(|rule| !configured_names.contains(&rule.name()))
        .chain(configured)
        .map(Some)
        .collect();
    let known_rules: Vec<&'static str> = available.iter().flatten().map(|rule| rule.name()).collect();
    let mut rules = Vec::new();
    let mut take = |rule_name: &str, rules: &mut Vec<Box<dyn Rule>>| {
        let slot = available
            .iter_mut()
            .find(|slot| slot.as_ref().is_some_and(|rule| rule.name() == rule_name));
        if let Some(rule) = slot.and_then(Option::take) {
            rules.push(rule);
        }
    };
    for set_name in set_names {
        let Some((_, set_rules)) = SETS.iter().find(|(name, _)| name == set_name) else {
            let known: Vec<&str> = SETS.iter().map(|(name, _)| *name).collect();
            return Err(format!("unknown set {set_name:?}, pick one of: {}", known.join(", ")));
        };
        for rule_name in *set_rules {
            take(rule_name, &mut rules);
        }
    }
    for rule_name in rule_names {
        if known_rules.contains(&rule_name.as_str()) {
            take(rule_name, &mut rules);
            continue;
        }
        let ported = crate::rectorskip::rector_rule_names(rule_name, &known_rules);
        if ported.is_empty() {
            return Err(format!("unknown rule {rule_name:?}"));
        }
        for rule_name in ported {
            take(rule_name, &mut rules);
        }
    }
    move_never_after_void(&mut rules);
    // a property is privatized only once its class is final, the call rewrites and the useless tags go last;
    // stable, so the other rules keep their order
    rules.sort_by_key(|rule| {
        (
            rule.name() != "finalize-test-case-class"
                && !ANNOTATION_TO_ATTRIBUTE_RULES.contains(&rule.name())
                && rule.name() != OWN_CLASS_NAME_RULE,
            USELESS_TAG_RULES.contains(&rule.name()),
            CALL_REWRITE_RULES.contains(&rule.name()),
            rule.name() == DOCBLOCK_PARAM_TYPE_RULE,
        )
    });
    for (rule_name, earlier) in RUN_AFTER {
        move_after(&mut rules, rule_name, earlier);
    }
    Ok(rules)
}

/// Runs after the rules narrowing the `@param` docblock it reads, as Rector's next pass over the changed file does.
const DOCBLOCK_PARAM_TYPE_RULE: &str = "doctrine-collection-setter-param-native-type";

/// Runs first, so the return type rules read the `new self` it leaves, as Rector visits a class before its methods.
const OWN_CLASS_NAME_RULE: &str = "own-class-name-to-self";

/// Run first, so the other rules read the attributes they add, as Rector visits a node before its attributes.
const ANNOTATION_TO_ATTRIBUTE_RULES: [&str; 2] = ["annotation-to-attribute", "nested-annotation-to-attribute"];

/// Rules that change what another one leaves, with that rule: they run after it whatever the given order, as Rector
/// runs the rules again on a file they changed.
const RUN_AFTER: [(&str, &str); 10] = [
    (
        "add-private-method-param-return-type",
        "add-private-method-dim-fetch-array-param-type",
    ),
    (
        "add-public-protected-method-param-return-type",
        "add-private-method-dim-fetch-array-param-type",
    ),
    ("add-return-type-declaration", "rename-class"),
    (
        "assert-false-strpos-to-contains",
        "assert-same-bool-null-to-specific-method",
    ),
    ("command-configure-to-attribute", "command-property-to-attribute"),
    ("downgrade-new-in-initializer", "downgrade-property-promotion"),
    ("downgrade-new-in-initializer", "downgrade-readonly-property"),
    ("remove-dead-instance-of", "explicit-nullable-object-instance"),
    ("remove-dead-statement", "remove-unused-variable-assign"),
    ("split-double-assign", "remove-unused-private-property"),
];

/// Moves the rule right after the earlier one, when it runs before it.
fn move_after(rules: &mut Vec<Box<dyn Rule>>, rule_name: &str, earlier: &str) {
    let position = |name: &str| rules.iter().position(|rule| rule.name() == name);
    if let (Some(from), Some(to)) = (position(rule_name), position(earlier))
        && from < to
    {
        rules[from..=to].rotate_left(1);
    }
}

/// Run after the rules typing the methods around the call or comparison they rewrite, as Rector visits a method
/// before its expressions: they read `get_class()` as PHPStan types it, not the `::class` it becomes, and a returned
/// `rename() === true` as the bool it is by its syntax.
const CALL_REWRITE_RULES: [&str; 3] = [
    "get-class-to-class-constant",
    "this-class-to-static-class",
    "simplify-bool-identical-true",
];

/// Run last, as a tag is useless only once the other rules have added the native type.
const USELESS_TAG_RULES: [&str; 8] = [
    "remove-magic-method-void-return-tag",
    "remove-useless-param-tag",
    "remove-useless-return-tag",
    "remove-mixed-tags-over-native-type",
    "remove-class-over-scalar-tags",
    "remove-useless-union-return-tag",
    "remove-useless-var-tag",
    "remove-null-tags",
];

/// Runs the never rules for methods after the void ones, whatever the sets'
/// order: Rector adds `void` on the class, before it visits its methods.
fn move_never_after_void(rules: &mut Vec<Box<dyn Rule>>) {
    let Some(last_void) = rules.iter().rposition(|rule| METHOD_VOID_RULES.contains(&rule.name())) else {
        return;
    };
    let (never, others): (Vec<_>, Vec<_>) = rules
        .drain(..=last_void)
        .partition(|rule| METHOD_NEVER_RULES.contains(&rule.name()));
    rules.splice(0..0, others.into_iter().chain(never));
}

const METHOD_VOID_RULES: [&str; 3] = [
    "add-private-method-void-return-type",
    "add-protected-method-void-return-type",
    "add-public-method-void-return-type",
];

const METHOD_NEVER_RULES: [&str; 2] = [
    "add-private-method-never-return-type",
    "add-public-protected-method-never-return-type",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::ProjectCollector;

    #[test]
    fn every_listed_rule_is_registered() {
        let data = ProjectCollector::default().finish();
        let all: Vec<_> = phpunit_rules(&data)
            .into_iter()
            .chain(return_type_rules(&data))
            .chain(dead_code_rules(&data))
            .chain(doctrine_rules(&data))
            .chain(pest_rules(&data))
            .chain(symfony_rules(&data))
            .chain(downgrade_rules(&data))
            .chain(dead_doc_rules(&data))
            .chain(core_rules(&data))
            .collect();
        let registered: Vec<&str> = all.iter().map(|rule| rule.name()).collect();
        for (set_name, rule_names) in SETS {
            for rule_name in *rule_names {
                assert!(
                    registered.contains(rule_name),
                    "{set_name}: {rule_name} is not registered"
                );
            }
        }
    }

    #[test]
    fn names_the_own_class_self_before_typing_the_return() {
        let source =
            "<?php\n\nfinal class Money\n{\n    public function copy()\n    {\n        return new Money();\n    }\n}\n";
        let mut collector = ProjectCollector::default();
        crate::testing::with_root(source, |_, root| {
            collector.collect(std::path::Path::new("test.php"), root)
        });
        let data = collector.finish();
        let rule_names = [
            "add-public-protected-method-exact-class-return-type".to_string(),
            "own-class-name-to-self".to_string(),
        ];
        let picked = rules(&[], &rule_names, Vec::new(), &data).expect("known rules");
        let printed = crate::testing::with_root(source, |arena, root| {
            crate::rector::Rector::new(picked).process(arena, root);
            crate::testing::print(root)
        });
        assert_eq!(
            printed,
            "<?php\n\nfinal class Money\n{\n    public function copy(): self\n    {\n        return new self();\n    }\n}\n"
        );
    }

    #[test]
    fn returns_the_param_type_the_dim_fetch_rule_adds() {
        let source = "<?php\n\nfinal class Sorter\n{\n    private function move($items, $from)\n    {\n        unset($items[$from + 1]);\n\n        return $items;\n    }\n}\n";
        let mut collector = ProjectCollector::default();
        crate::testing::with_root(source, |_, root| {
            collector.collect(std::path::Path::new("test.php"), root)
        });
        let data = collector.finish();
        let rule_names = [
            "add-private-method-param-return-type".to_string(),
            "add-private-method-dim-fetch-array-param-type".to_string(),
        ];
        let picked = rules(&[], &rule_names, Vec::new(), &data).expect("known rules");
        let printed = crate::testing::with_root(source, |arena, root| {
            crate::rector::Rector::new(picked).process(arena, root);
            crate::testing::print(root)
        });
        assert_eq!(
            printed,
            "<?php\n\nfinal class Sorter\n{\n    private function move(array $items, $from): array\n    {\n        unset($items[$from + 1]);\n\n        return $items;\n    }\n}\n"
        );
    }

    #[test]
    fn privatizes_properties_after_finalizing_the_test() {
        let source = "<?php\n\nclass SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    protected $item;\n}\n";
        let vendor = "<?php\nnamespace PHPUnit\\Framework;\nabstract class TestCase {}";
        let mut collector = ProjectCollector::default();
        for collected in [vendor, source] {
            crate::testing::with_root(collected, |_, root| {
                collector.collect(std::path::Path::new("test.php"), root)
            });
        }
        let data = collector.finish();
        let sets = ["privatization".to_string()];
        let rule_names = ["finalize-test-case-class".to_string()];
        let picked = rules(&sets, &rule_names, Vec::new(), &data).expect("known set and rule");
        let printed = crate::testing::with_root(source, |arena, root| {
            crate::rector::Rector::new(picked).process(arena, root);
            crate::testing::print(root)
        });
        assert_eq!(
            printed,
            "<?php\n\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    private $item;\n}\n"
        );
    }

    #[test]
    fn runs_annotation_to_attribute_before_the_rules_reading_its_attributes() {
        let data = ProjectCollector::default().finish();
        let configured: Vec<Box<dyn Rule>> = vec![
            Box::new(crate::rule::core::rename_class::RenameClass::new()),
            Box::new(crate::rule::core::annotation_to_attribute::AnnotationToAttribute::default()),
        ];
        let rule_names = ["rename-class".to_string(), "annotation-to-attribute".to_string()];
        let picked = rules(&[], &rule_names, configured, &data).expect("known rules");
        let names: Vec<&str> = picked.iter().map(|rule| rule.name()).collect();
        assert_eq!(names, ["annotation-to-attribute", "rename-class"]);
    }

    #[test]
    fn types_methods_by_what_they_return_before_the_run() {
        let data = ProjectCollector::default().finish();
        let picked = rules(
            &["php80".to_string(), "type-declaration".to_string()],
            &[],
            Vec::new(),
            &data,
        )
        .expect("known sets");
        let method = |name: &str, return_type: &str, body: &str| {
            format!("    private function {name}(){return_type}\n    {{\n        return {body};\n    }}\n")
        };
        let class = |methods: &[String]| {
            format!(
                "<?php\n\nfinal class A\n{{\n    public $event;\n\n{}}}\n",
                methods.join("\n")
            )
        };
        let source = class(&[
            method("displayName", "", "get_class($this->event)"),
            method("name", "", "'a'"),
            method("label", "", "$this->name()"),
        ]);
        let printed = crate::testing::with_root(&source, |arena, root| {
            crate::rector::Rector::new(picked).process(arena, root);
            crate::testing::print(root)
        });
        // get_class() of what may hold anything, read before it becomes `::class`; name() typed in the same run
        // leaves label() untyped, as Rector reads the methods before its changes
        let expected = class(&[
            method("displayName", ": string|false", "$this->event::class"),
            method("name", ": string", "'a'"),
            method("label", "", "$this->name()"),
        ]);
        assert_eq!(printed, expected);
    }

    #[test]
    fn removes_useless_tags_after_adding_types() {
        let data = ProjectCollector::default().finish();
        let picked = rules(
            &["dead-code".to_string(), "type-declaration".to_string()],
            &[],
            Vec::new(),
            &data,
        )
        .expect("known sets");
        let source = "<?php\n\n/** @return void */\nfunction add()\n{\n    echo 1;\n}\n";
        let printed = crate::testing::with_root(source, |arena, root| {
            crate::rector::Rector::new(picked).process(arena, root);
            crate::testing::print(root)
        });
        assert_eq!(printed, "<?php\n\nfunction add(): void\n{\n    echo 1;\n}\n");
    }

    #[test]
    fn passes_the_project_php_version_to_rules() {
        let mut collector = ProjectCollector::default();
        collector.set_php_version(Some(php_parser::version::Version::new(7, 4)));
        let data = collector.finish();
        let picked = rules(
            &[],
            &["data-provider-annotation-to-attribute".to_string()],
            Vec::new(),
            &data,
        )
        .expect("known rule");
        let source = "<?php

final class BridgeImplementationTest extends \\PHPUnit\\Framework\\TestCase
{
    /**
     * @dataProvider dataBridgesProvider
     */
    public function testClassName($path): void
    {
    }
}
";
        crate::testing::assert_rule(picked[0].as_ref(), source, source);
    }

    #[test]
    fn picks_single_rules_once() {
        let data = ProjectCollector::default().finish();
        let picked = rules(
            &["phpunit-code-quality".to_string()],
            &["flip-assert".to_string(), "get-mock-to-create-mock".to_string()],
            Vec::new(),
            &data,
        )
        .expect("known rules");
        assert_eq!(picked.len(), PHPUNIT_CODE_QUALITY.len() + 1);
        assert_eq!(picked.last().map(|rule| rule.name()), Some("get-mock-to-create-mock"));
    }

    #[test]
    fn picks_a_single_rule_outside_any_set() {
        let data = ProjectCollector::default().finish();
        let picked = rules(&[], &["remove-useless-param-tag".to_string()], Vec::new(), &data).expect("known rule");
        assert_eq!(
            picked.iter().map(|rule| rule.name()).collect::<Vec<_>>(),
            ["remove-useless-param-tag"]
        );
    }

    #[test]
    fn picks_the_ports_of_a_rector_rule() {
        let data = ProjectCollector::default().finish();
        for rector_rule in [
            "Rector\\TypeDeclaration\\Rector\\ClassLike\\AddVoidReturnTypeWhereNoReturnRector",
            "AddVoidReturnTypeWhereNoReturnRector",
            "add-void-return-type-where-no-return",
        ] {
            let picked = rules(&[], &[rector_rule.to_string()], Vec::new(), &data).expect("known Rector rule");
            assert_eq!(
                picked.iter().map(|rule| rule.name()).collect::<Vec<_>>(),
                [
                    "add-private-method-void-return-type",
                    "add-protected-method-void-return-type",
                    "add-public-method-void-return-type"
                ],
                "{rector_rule}"
            );
        }
    }

    #[test]
    fn runs_the_method_never_rules_after_the_void_ones() {
        let data = ProjectCollector::default().finish();
        let set_names = ["php81".to_string(), "type-declaration".to_string()];
        let picked = rules(&set_names, &[], Vec::new(), &data).expect("known sets");
        let position = |name: &str| picked.iter().position(|rule| rule.name() == name);
        for never in METHOD_NEVER_RULES {
            for void in METHOD_VOID_RULES {
                assert!(position(never) > position(void), "{never} runs before {void}");
            }
        }
    }

    #[test]
    fn runs_a_rule_after_the_one_whose_output_it_changes() {
        let data = ProjectCollector::default().finish();
        let names = |rule_names: &[&str]| -> Vec<&'static str> {
            let rule_names: Vec<String> = rule_names.iter().map(|name| (*name).to_string()).collect();
            rules(&[], &rule_names, Vec::new(), &data)
                .expect("rules")
                .iter()
                .map(|rule| rule.name())
                .collect()
        };

        assert_eq!(
            names(&[
                "command-configure-to-attribute",
                "response-status-code",
                "command-property-to-attribute"
            ]),
            [
                "response-status-code",
                "command-property-to-attribute",
                "command-configure-to-attribute"
            ]
        );
        assert_eq!(
            names(&["downgrade-new-in-initializer", "downgrade-readonly-property"]),
            ["downgrade-readonly-property", "downgrade-new-in-initializer"]
        );
        assert_eq!(
            names(&["command-property-to-attribute", "command-configure-to-attribute"]),
            ["command-property-to-attribute", "command-configure-to-attribute"]
        );
    }

    #[test]
    fn dead_code_runs_the_tag_rules_matching_rector() {
        let data = ProjectCollector::default().finish();
        let picked = rules(&["dead-code".to_string()], &[], Vec::new(), &data).expect("known set");
        let names: Vec<_> = picked.iter().map(|rule| rule.name()).collect();
        assert!(names.contains(&"remove-useless-param-tag"));
        assert!(names.contains(&"remove-useless-return-tag"));
        assert!(!names.contains(&"remove-redundant-tags"));
    }

    /// Rules with no Rector counterpart, ported from coding standard fixers or written for rustor.
    const NOT_FROM_RECTOR: &[&str] = &[
        "add-constant-visibility",
        "add-foreach-var-tag-variable-name",
        "add-missing-property-var-tag",
        "add-private-method-object-param-type",
        "add-private-method-object-return-type",
        "add-var-param-tag-variable-name",
        "collection-generic-int-key",
        "convert-array-shape-docblock",
        "correct-near-match-param-tag-name",
        "correct-param-tag-name",
        "else-if-to-elseif",
        "finalize-classes-without-children",
        "fix-docblock-tags",
        "inline-property-fetch-variable",
        "lowercase-cast",
        "lowercase-constants",
        "lowercase-logical-operator",
        "lowercase-type-keyword",
        "move-param-tag-variable-before-description",
        "native-bool-arg-to-bool",
        "new-without-parens",
        "no-leading-import-slash",
        "nullable-union-docblock-type",
        "reformat-docblocks",
        "remove-dead-initial-assign",
        "remove-empty-docblock-opening-line",
        "remove-extra-docblock-asterisk",
        "remove-mismatching-tags",
        "remove-param-description-duplicate-name",
        "remove-placeholder-docblock-tags",
        "remove-redundant-tags",
        "remove-useless-comments",
        "short-scalar-cast",
        "short-scalar-docblock-type",
        "single-space-use-import",
        "sort-use-imports",
        "var-tag-above-method-to-param-return",
    ];

    #[test]
    fn every_rule_refers_to_a_rector_rule() {
        let data = ProjectCollector::default().finish();
        let all: Vec<_> = phpunit_rules(&data)
            .into_iter()
            .chain(return_type_rules(&data))
            .chain(dead_code_rules(&data))
            .chain(doctrine_rules(&data))
            .chain(pest_rules(&data))
            .chain(symfony_rules(&data))
            .chain(downgrade_rules(&data))
            .chain(dead_doc_rules(&data))
            .chain(core_rules(&data))
            .collect();
        let missing: Vec<&str> = all
            .iter()
            .map(|rule| rule.name())
            .filter(|name| !crate::rectorskip::is_ported_from_rector(name) && !NOT_FROM_RECTOR.contains(name))
            .collect();
        assert!(
            missing.is_empty(),
            "add these rules to scripts/rector-classes.txt or NOT_FROM_RECTOR: {missing:?}"
        );
    }

    #[test]
    fn rejects_unknown_set() {
        let data = ProjectCollector::default().finish();
        assert!(rules(&["nope".to_string()], &[], Vec::new(), &data).is_err());
        assert!(rules(&[], &["nope".to_string()], Vec::new(), &data).is_err());
    }
}
