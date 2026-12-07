//! Named groups of rules, mirroring reco's sets. Rules run in the order listed.

use crate::rector::Rule;
use crate::registry::{
    ProjectData, dead_code_rules, dead_doc_rules, doctrine_rules, downgrade_rules, pest_rules, phpunit_rules,
    return_type_rules, symfony_rules,
};

/// Stricter assertions, attributes over annotations.
const PHPUNIT: &[&str] = &[
    "direct-instance-over-mock-arg",
    "add-method-mock-object-return-type",
    "add-mock-object-property-type",
    "add-intersection-param-to-mock-object-param",
    "add-intersection-var-to-mock-object-property",
    "add-stub-intersection-var-to-stub-property",
    "add-param-type-from-depends",
    "add-return-type-to-depended",
    "add-see-test-annotation",
    "construct-class-method-to-set-up-test-case",
    "inline-stub-property-to-create-stub-method-call",
    "add-instanceof-assert-for-nullable-argument",
    "remove-empty-test-method",
    "no-setup-with-parent-call-override",
    "assert-class-to-this-assert",
    "change-mock-object-return-union-to-intersection",
    "data-provider-array-items-newlined",
    "add-keys-exists-assert-for-key-use",
    "add-instanceof-assert-for-nullable-instance",
    "bare-create-mock-assign-to-direct-use",
    "entity-document-create-mock-to-direct-new",
    "remove-standalone-create-mock",
    "replace-test-annotation-with-prefixed-function",
    "prefer-phpunit-this-call",
    "single-mock-property-type",
    "remove-never-used-mock-property",
    "narrow-unused-set-up-defined-property",
    "test-with-to-data-provider",
    "simplify-foreach-instance-of",
    "assert-comparison-to-specific-method",
    "assert-compare-on-countable-with-method-to-assert-count",
    "assert-func-call-to-phpunit-assert",
    "yield-data-provider",
    "decorate-will-return-map-with-expects-mock",
    "assert-array-casted-object-to-assert-same",
    "void-method-with-callback-to-will-return-callback",
    "type-will-return-callable-arrow-function",
    "assert-empty-nullable-object-to-assert-instanceof",
    "assert-equals-float-to-equals-with-delta",
    "assert-equals-to-same",
    "assert-false-strpos-to-contains",
    "assert-instance-of-comparison",
    "assert-isset-to-specific-method",
    "assert-not-operator",
    "assert-same-bool-null-to-specific-method",
    "assert-same-true-false-to-assert-true-false",
    "assert-that-to-direct-assert",
    "assert-true-false-to-specific-method",
    "callback-single-assert-to-simpler",
    "flip-assert",
    "match-assert-same-expected-type",
    "merge-with-callable-and-will-return",
    "narrow-identical-with-consecutive",
    "narrow-single-will-return-callback",
    "remove-expect-any-from-mock",
    "string-cast-assert-string-contains-string",
    "use-specific-will-method",
    "use-specific-with-method",
    "simpler-with-is-instance-of",
    "single-with-consecutive-to-with",
    "will-return-callback-fallback-to-return-false",
    "with-callback-identical-to-standalone-asserts",
    "scalar-argument-to-expected-param-type",
    "data-provider-annotation-to-attribute",
    "test-with-annotation-to-attribute",
    "ticket-annotation-to-attribute",
    "depends-annotation-to-attribute",
    "requires-annotation-to-attribute",
    "covers-annotation-to-attribute",
];

/// Migrations to the API of a newer PHPUnit version.
const PHPUNIT_UPGRADE: &[&str] = &[
    "get-mock-to-create-mock",
    "get-mock-builder-to-create-mock",
    "delegate-exception-arguments",
    "exception-annotation-to-expect-exception",
    "scenario-to-test-annotation",
    "remove-data-provider-test-prefix",
    "add-does-not-perform-assertion-to-non-asserting-test",
    "specific-assert-contains",
    "specific-assert-contains-without-identity",
    "assert-regexp",
    "specific-assert-internal-type",
    "assert-equals-parameter-to-specific-methods-type",
    "explicit-php-error-api",
    "replace-at-method-with-desired-matcher",
    "test-listener-to-hooks",
    "property-exists-without-assert",
    "remove-set-methods-method-call",
    "add-prophecy-trait",
    "parent-test-class-constructor",
    "public-data-provider-class-method",
    "static-data-provider-class-method",
    "with-consecutive",
    "assert-contains-only-method-call",
    "assert-is-type-method-call",
    "any-matcher-to-new-any-invoked-count",
    "remove-override-final-construct-test-case",
    "named-argument-for-data-provider",
    "expects-param-to-mock-object",
    "mock-object-arg-create-stub-to-create-mock",
    "allow-mock-objects-for-data-provider",
    "allow-mock-objects-where-parent-class",
    "explicit-mock-expects-call",
    "create-stub-in-coalesce-arg",
    "create-stub-over-create-mock-arg",
    "expression-create-mock-to-create-stub",
    "property-create-mock-to-create-stub",
    "mock-object-var-to-stub",
];

/// Style preferences, some opposite to each other - pick the rules with care.
const PHPUNIT_STYLE: &[&str] = &[
    "prefer-phpunit-self-call",
    "prefer-tests-with-camel-case",
    "prefer-tests-with-snake-case",
    "declare-strict-types-tests",
];

/// Void and scalar return types, where every return proves the type.
const RETURN_TYPE: &[&str] = &[
    "add-private-method-bool-return-type",
    "add-private-method-int-float-return-type",
    "add-private-method-string-return-type",
    "add-private-method-void-return-type",
    "add-protected-method-void-return-type",
    "add-public-method-void-return-type",
    "add-closure-void-return-type",
    "add-function-void-return-type",
    "add-public-protected-method-bool-return-type",
    "add-public-protected-method-int-float-return-type",
    "add-public-protected-method-string-return-type",
    "add-method-native-bool-call-return-type",
    "add-method-strict-string-return-type",
    "add-method-strict-numeric-return-type",
];

/// Unused code, dead branches and no-op statements.
const DEAD_CODE: &[&str] = &[
    "remove-unused-method-call-args",
    "remove-unused-imports",
    "inline-property-fetch-variable",
    "remove-dead-initial-assign",
    "remove-unused-foreach-key",
    "remove-self-assign",
    "remove-unused-private-method",
    "remove-unused-private-class-constant",
    "remove-unused-private-property",
    "remove-empty-class-method",
    "remove-construct-return-value",
    "remove-dead-loop",
    "remove-dead-if-block",
    "remove-unused-private-method-param",
    "remove-tests-overridden-private-method-param",
    "remove-unused-public-method-param",
    "remove-unused-promoted-property",
    "remove-unused-variable-assign",
    "remove-unused-closure-use",
    "remove-duplicated-array-key",
    "simplify-if-else-with-same-content",
    "remove-null-property-initialization",
    "remove-dead-statement",
    "remove-dead-try-catch",
    "remove-and-true",
    "direct-return",
    "remove-unreachable-statement",
    "remove-dead-continue",
    "remove-duplicated-case-in-switch",
    "remove-double-assign",
    "remove-null-arg-on-null-default-param",
    "remove-parent-call-without-parent",
    "remove-unused-constructor-param",
    "remove-unused-non-empty-array-before-foreach",
    "remove-dead-condition-above-return",
    "remove-next-same-value-condition",
    "remove-overridden-assign-before-if-else",
    "remove-concat-autocast",
    "remove-useless-ternary",
    "ternary-to-boolean-and",
    "remove-dead-zero-and-one-operation",
    "replace-block-to-its-stmts",
    "remove-php-version-check",
    "remove-condition-exact-return",
    "remove-recasting",
    "reduce-always-false-if-or",
    "remove-always-true-if-condition",
    "remove-double-self-assign",
    "remove-dead-instance-of",
    "remove-typed-property-dead-instance-of",
    "remove-default-value-from-assigned-property",
    "remove-useless-assign-from-property-promotion",
    "remove-argument-from-default-parent-call",
    "remove-parent-delegating-class-method",
    "remove-dead-catch",
    "remove-null-named-arg-on-null-default-param",
    "remove-redundant-type-check",
    "remove-filter-var-on-exact-type",
    "remove-dead-instance-of-assert",
    "remove-refactor-duplicated-node-instance-check",
];

/// Doctrine code improvements: typed collections, attribute mapping.
const DOCTRINE: &[&str] = &[
    "doctrine-column-type-to-types-constant",
    "doctrine-add-get-reference-type",
    "doctrine-correct-default-types-on-entity-property",
    "doctrine-typed-property-from-column-type",
    "doctrine-typed-property-from-to-one-relation-type",
    "doctrine-array-dim-fetch-assign-to-add-collection-call",
    "doctrine-array-offset-set-to-set-collection-call",
    "doctrine-collection-getter-native-type",
    "doctrine-collection-param-type-setter-to-collection-property",
    "doctrine-collection-docblock-generic-type",
    "doctrine-initialize-collection-in-constructor",
    "doctrine-complete-property-docblock-from-to-many",
    "doctrine-complete-return-docblock-from-to-many",
    "doctrine-complete-param-docblock-from-setter-to-collection",
    "doctrine-collection-setter-param-native-type",
    "doctrine-default-collection-key",
    "doctrine-narrow-array-collection-to-collection",
    "doctrine-narrow-param-union-to-collection",
    "doctrine-narrow-return-union-to-collection",
    "doctrine-remove-null-from-nullable-collection-type",
    "doctrine-return-array-to-new-array-collection",
    "doctrine-return-collection-docblock",
    "doctrine-remove-null-from-instantiated-array-collection-property",
    "doctrine-empty-on-collection-to-is-empty-call",
    "doctrine-remove-assert-not-null-on-collection",
    "doctrine-remove-coalesce-assign-on-collection",
    "doctrine-array-map-on-collection-to-array",
    "doctrine-array-merge-on-collection-to-array",
    "doctrine-current-on-collection-to-array",
    "doctrine-in-array-on-collection-to-contains-call",
    "doctrine-remove-if-collection-identical-to-null",
    "doctrine-remove-if-instanceof-collection",
    "doctrine-remove-is-array-on-collection",
    "doctrine-remove-useless-is-empty-assign",
    "doctrine-assert-null-on-collection-to-assert-empty",
    "doctrine-assert-same-count-on-collection-to-assert-count",
    "doctrine-set-array-to-new-collection",
    "doctrine-remove-new-array-collection-wrap",
    "doctrine-remove-new-array-collection-outside-constructor",
    "doctrine-remove-nullsafe-on-collection",
    "doctrine-narrow-property-union-to-collection",
    "doctrine-typed-property-from-to-many-relation-type",
];

/// Migrations of Doctrine ORM, DBAL and bundle code to the API of a newer version.
const DOCTRINE_UPGRADE: &[&str] = &[
    "doctrine-replace-fetch-all-method-call",
    "doctrine-extract-array-arg-on-query-builder-select",
    "doctrine-migrate-query-builder-reset-query-part",
    "doctrine-query-builder-execute-to-execute-query-or-statement",
    "doctrine-composite-expression-add-multiple-to-with",
    "doctrine-platform-get-name-to-instanceof",
    "doctrine-execute-query-params-to-bind-value",
    "doctrine-replace-lifecycle-event-args",
    "doctrine-add-annotation-to-repository",
    "doctrine-event-subscriber-interface-to-attribute",
    "doctrine-criteria-ordering-constants-deprecation",
    "doctrine-iterate-to-to-iterable",
    "doctrine-cast-expr-to-string",
    "doctrine-set-parameters-array-to-collection",
    "doctrine-order-by-attribute-sort-direction",
    "doctrine-query-builder-sort-direction",
    "doctrine-entity-manager-create-to-constructor",
    "doctrine-get-listeners-to-get-all-listeners",
    "doctrine-id-generator-parent-to-interface",
    "doctrine-mapping-array-access-to-property-fetch",
    "doctrine-mapping-type-deprecated-name",
    "doctrine-one-to-one-and-index-positional-args-to-named-args",
    "doctrine-pdo-param-type-to-parameter-type",
    "doctrine-remove-collection-per-class-inheritance-type",
    "doctrine-add-dependent-fixture-interface",
    "doctrine-aggregation-builder-execute-to-get-aggregation",
    "doctrine-arbitrary-join-with-to-on",
    "doctrine-column-default-string-to-default-expression",
    "doctrine-column-type-instance-to-type-name",
    "doctrine-criteria-first-result-null-to-zero",
    "doctrine-criteria-order-to-sort-direction",
    "doctrine-date-interval-int-to-numeric-string",
    "doctrine-remove-no-op-configuration-method-call",
    "doctrine-remove-null-lock-mode-from-repository-find",
    "doctrine-remove-nullable-from-primary-key-join-column",
    "doctrine-remove-proxy-configuration-method-call",
    "doctrine-split-delete-update-alias-arg",
    "doctrine-statement-execute-to-execute-query-or-execute-statement",
    "doctrine-transactional-to-wrap-in-transaction",
    "doctrine-typed-expression-to-expression-with-return-type",
    "doctrine-use-result-cache-to-enable-result-cache",
];

/// Migrations of Pest tests to the API of a newer Pest version.
const PEST_UPGRADE: &[&str] = &[
    "pest-tap-to-defer",
    "pest-expect-object-to-have-method-to-class",
    "pest-theme-to-printer",
    "pest-uses-compact-to-printer-compact",
    "pest-remove-covers-nothing",
];

/// Symfony code improvements: constructor injection, attributes, typed config.
const SYMFONY: &[&str] = &[
    "param-type-from-route-required-regex",
    "single-condition-security-attribute-to-is-granted",
    "split-and-security-attribute-to-is-granted",
    "request-is-main",
    "response-status-code",
    "remove-unused-request-param",
    "request-query-to-map-query-parameter",
    "response-return-type-controller-action",
    "assert-same-response-code-with-debug-contents",
    "parameter-bag-typed-get-method-call",
    "string-cast-debug-response",
    "cookie-constructor-defaults",
    "cookie-same-site-constant",
    "remove-constructor-autowire-service",
    "event-subscriber-method-return-void",
    "from-service-public-to-defaults-public",
    "event-subscriber-to-attribute",
    "event-listener-to-event-subscriber",
    "enable-validation-attributes",
    "merge-service-name-type",
    "service-tags-to-defaults-autoconfigure",
    "service-args-to-service-named-arg",
    "service-set-string-name-to-class-name",
    "url-generator-reference-type",
    "command-get-by-type-to-constructor-injection",
    "controller-get-by-type-to-constructor-injection",
    "get-by-symfony-string-to-constructor-injection",
    "container-get-name-to-type-in-tests",
    "load-validator-metadata-to-attribute",
    "yaml-flags-to-constant",
];

/// Upgrades to the API of newer Symfony versions.
const SYMFONY_UPGRADE: &[&str] = &[
    "add-violation-to-build-violation",
    "symfony-option-name",
    "change-collection-type-option-name-from-type-to-entry-type",
    "read-only-option-to-attribute",
    "console-exception-to-error-event-constant",
    "redirect-to-route",
    "remove-service-from-sensio-route",
    "change-string-collection-option-to-constant",
    "form-type-get-parent",
    "form-type-instance-to-class-const",
    "get-to-constructor-injection",
    "max-length-symfony-form-option-to-attr",
    "merge-method-annotation-to-route-annotation",
    "replace-sensio-route-annotation-with-symfony",
    "string-form-type-to-class",
    "symfony-parse-file",
    "symfony-get-request",
    "symfony-constraint-url-option",
    "symfony-container-builder-compile-env-argument",
    "symfony-form-is-valid",
    "symfony-var-dumper-test-trait-method-args",
    "symfony-get-extended-types-return-array",
    "symfony-root-node-tree-builder",
    "symfony-string-to-array-argument-process",
    "symfony-event-dispatcher-parent-construct",
    "symfony-convert-render-template-short-notation-to-bundle-syntax",
    "symfony-get-currency-bundle-method-calls-to-intl",
    "symfony-make-dispatch-first-argument-event",
    "symfony-twig-bundle-filesystem-loader-to-twig",
    "symfony-console-execute-return-int",
    "symfony-authorization-checker-is-granted-extractor",
    "logout-handler-to-logout-event-subscriber",
    "logout-success-handler-to-logout-event-subscriber",
    "symfony-web-link-string-relations-to-constants",
    "command-constant-return-code",
    "previous-admin-role-to-is-impersonator",
    "response-create-to-new",
    "route-collection-builder-to-routing-configurator",
    "definition-alias-set-private-to-set-public",
    "reflection-extractor-enable-magic-call-extractor",
    "property-accessor-creation-boolean-to-flags",
    "property-path-mapper-to-data-mapper",
    "email-mode-to-constant",
    "form-builder-set-data-mapper",
    "validator-builder-enable-annotation-mapping",
    "binary-file-response-create-to-new-instance",
    "kernel-test-case-container-property-deprecation",
    "container-interface-service-to-service-container",
    "error-names-property-to-constant",
    "message-handler-interface-to-attribute",
    "message-subscriber-interface-to-attribute",
    "command-property-to-attribute",
    "command-configure-to-attribute",
    "param-and-env-attribute",
    "param-converter-attribute-to-map-entity-attribute",
    "signalable-command-interface-return-type",
    "route-requirement-string-to-constant",
    "security-attribute-to-is-granted-attribute",
    "argument-value-resolver-to-value-resolver",
    "push-request-to-request-stack-constructor",
    "get-helper-controller-to-service",
    "add-vote-argument-to-vote-on-attribute",
    "add-format-argument-to-ulid-is-valid",
    "remove-erase-credentials-from-authenticator-manager",
    "remove-erase-credentials",
    "remove-annotated-classes-to-compile",
    "remove-browser-use-html5-parser-call",
    "remove-crawler-use-html5-parser-argument",
    "remove-csv-encoder-escape-char",
    "remove-persistent-token-user-class-argument",
    "remove-remember-me-details-subclass-user-fqcn-param",
    "remove-remember-me-details-user-fqcn-argument",
    "remove-remember-me-token-secret-argument",
    "remove-firewall-dispatcher-argument",
    "remove-firewall-listener-dispatcher-argument",
    "remove-schedule-dispatcher-argument",
    "remove-signing-serializer-message-types-argument",
    "magic-closure-twig-extension-to-native-methods",
    "lint-null-names-to-ignore-unknown-variables-flag",
    "schedule-with-to-add",
    "rename-copy-on-windows-option-to-follow-symlinks",
    "command-default-name-to-as-command-attribute",
    "command-help-to-attribute",
    "authorization-checker-to-access-decision-manager-in-voter",
    "constraint-options-to-named-arguments",
    "constraint-validator-validate-to-validate-in-context",
    "nested-options-set-default-to-set-options",
    "redispatch-message-to-transport-names-stamp",
    "get-filters-and-functions-to-as-twig-attribute",
    "empty-base-path-to-root",
    "get-nested-exceptions-to-get-wrapped-exceptions",
    "invokable-command-input-attribute",
    "group-sequence-value-key-to-list",
    "import-map-config-reader-split-to-import-map-entry",
    "masterminds-parser-to-native-parser",
    "twig-simple-function-and-filter",
    "tagged-locator-to-autowire-locator",
    "translatable-message-string-cast-to-get-message",
    "command-set-code-closure-types",
    "narrow-event-dispatcher-autowiring-type",
    "narrow-json-streamer-autowiring-type",
    "narrow-rate-limiter-factory-autowiring-type",
    "request-bag-property-assign-to-replace",
    "route-loader-interface-to-attribute",
    "route-attribute-getter-to-property",
    "serializer-attribute-getter-to-property",
    "add-admin-recipients-provider-interface",
    "add-default-protocol-to-url-type",
    "add-require-tld-to-url-constraint",
    "choice-list-to-choices-named-argument",
    "cacheable-supports-method-to-get-supported-types",
    "add-get-supported-types-to-normalizer",
    "application-add-to-add-command",
];

const DOWNGRADE_PHP86: &[&str] = &["downgrade-clamp"];

const DOWNGRADE_PHP85: &[&str] = &[
    "downgrade-array-first-last",
    "downgrade-void-cast",
    "downgrade-final-property-promotion",
    "downgrade-pipe-operator",
];

const DOWNGRADE_PHP84: &[&str] = &[
    "downgrade-exit-named-argument",
    "downgrade-rounding-mode-enum",
    "downgrade-final-property",
    "downgrade-deprecated-attribute",
    "downgrade-new-method-call-without-parentheses",
    "downgrade-array-all",
    "downgrade-array-any",
    "downgrade-array-find",
    "downgrade-array-find-key",
];

const DOWNGRADE_PHP83: &[&str] = &[
    "downgrade-typed-class-const",
    "downgrade-readonly-anonymous-class",
    "downgrade-dynamic-class-const-fetch",
    "downgrade-json-validate",
];

const DOWNGRADE_PHP82: &[&str] = &[
    "downgrade-arrow-function-never-return-type",
    "downgrade-reflection-method-has-prototype",
    "downgrade-standalone-null-true-false-return-type",
    "downgrade-union-intersection",
    "downgrade-iterator-count-to-array",
    "downgrade-readonly-class",
];

const DOWNGRADE_PHP81: &[&str] = &[
    "downgrade-php81-resource-return-to-object",
    "downgrade-pure-intersection-type",
    "downgrade-finalize-public-class-constant",
    "downgrade-never-type-declaration",
    "downgrade-first-class-callable-syntax",
    "add-return-type-will-change-attribute",
    "downgrade-new-in-initializer",
    "downgrade-array-is-list",
    "downgrade-octal-number",
    "downgrade-readonly-property",
    "downgrade-hash-algorithm-xx-hash",
    "downgrade-is-enum",
    "downgrade-set-accessible-reflection-property",
];

const DOWNGRADE_PHP80: &[&str] = &[
    "downgrade-non-capturing-catches",
    "downgrade-class-on-object-to-get-class",
    "downgrade-remove-return-type-from-clone",
    "downgrade-abstract-private-method-in-trait",
    "downgrade-string-return-type-on-to-string",
    "downgrade-trailing-commas-in-param-use",
    "downgrade-dom-node-child-nodes-foreach",
    "downgrade-static-type-declaration",
    "downgrade-throw-expr",
    "downgrade-str-contains",
    "downgrade-str-starts-with",
    "downgrade-str-ends-with",
    "downgrade-array-filter-nullable-callback",
    "downgrade-reflection-property-get-default-value",
    "downgrade-substr-falsy",
    "downgrade-union-type-declaration",
    "downgrade-union-type-typed-property",
    "downgrade-enum-to-constant-list-class",
    "downgrade-match-to-switch",
    "downgrade-instanceof-stringable",
    "downgrade-named-argument",
    "downgrade-mixed-type-declaration",
    "downgrade-mixed-type-typed-property",
    "downgrade-recursive-directory-iterator-has-children",
    "downgrade-property-promotion",
    "downgrade-number-format-no-fourth-arg",
    "downgrade-php80-resource-return-to-object",
    "downgrade-reflection-get-attributes",
    "downgrade-reflection-class-get-constants-filter",
    "downgrade-nullsafe-to-ternary-operator",
    "downgrade-arbitrary-expressions-support",
    "downgrade-php-token",
];

const DOWNGRADE_PHP74: &[&str] = &[
    "arrow-function-to-anonymous-function",
    "downgrade-array-spread",
    "downgrade-null-coalescing-operator",
    "downgrade-array-merge-call-without-arguments",
    "downgrade-strip-tags-call-with-array",
    "downgrade-typed-property",
    "downgrade-fread-fwrite-falsy-to-negation",
    "downgrade-proc-open-array-command-arg",
    "downgrade-numeric-literal-separator",
    "downgrade-previously-implemented-interface",
    "downgrade-reflection-get-type",
    "downgrade-contravariant-argument-type",
    "downgrade-covariant-return-type",
];

const DOWNGRADE_PHP73: &[&str] = &[
    "downgrade-trailing-commas-in-function-calls",
    "downgrade-trailing-commas-in-unset",
    "set-cookie-options-array-to-arguments",
    "downgrade-is-countable",
    "downgrade-flexible-heredoc-syntax",
    "downgrade-list-reference-assignment",
    "downgrade-php73-json-const",
    "downgrade-array-key-first-last",
];

const DOWNGRADE_PHP72: &[&str] = &[
    "downgrade-stream-isatty",
    "downgrade-json-decode-null-associative-arg",
    "downgrade-php72-json-const",
    "downgrade-preg-unmatched-as-null-constant",
    "downgrade-object-type-declaration",
];

const DEAD_DOC: &[&str] = &["remove-redundant-tags", "remove-useless-var-tag"];

pub const SETS: &[(&str, &[&str])] = &[
    ("phpunit", PHPUNIT),
    ("phpunit-upgrade", PHPUNIT_UPGRADE),
    ("phpunit-style", PHPUNIT_STYLE),
    ("return-type", RETURN_TYPE),
    ("dead-code", DEAD_CODE),
    ("doctrine", DOCTRINE),
    ("doctrine-upgrade", DOCTRINE_UPGRADE),
    ("pest-upgrade", PEST_UPGRADE),
    ("symfony", SYMFONY),
    ("symfony-upgrade", SYMFONY_UPGRADE),
    ("downgrade-php86", DOWNGRADE_PHP86),
    ("downgrade-php85", DOWNGRADE_PHP85),
    ("downgrade-php84", DOWNGRADE_PHP84),
    ("downgrade-php83", DOWNGRADE_PHP83),
    ("downgrade-php82", DOWNGRADE_PHP82),
    ("downgrade-php81", DOWNGRADE_PHP81),
    ("downgrade-php80", DOWNGRADE_PHP80),
    ("downgrade-php74", DOWNGRADE_PHP74),
    ("downgrade-php73", DOWNGRADE_PHP73),
    ("downgrade-php72", DOWNGRADE_PHP72),
    ("dead-doc", DEAD_DOC),
];

/// The rules of the named sets in set order, then the single rules in the given order, each rule once.
pub fn rules(set_names: &[String], rule_names: &[String], data: &ProjectData) -> Result<Vec<Box<dyn Rule>>, String> {
    let mut available: Vec<Option<Box<dyn Rule>>> = phpunit_rules(data)
        .into_iter()
        .chain(return_type_rules(data))
        .chain(dead_code_rules(data))
        .chain(doctrine_rules(data))
        .chain(pest_rules(data))
        .chain(symfony_rules(data))
        .chain(downgrade_rules(data))
        .chain(dead_doc_rules(data))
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
        if !known_rules.contains(&rule_name.as_str()) {
            return Err(format!("unknown rule {rule_name:?}"));
        }
        take(rule_name, &mut rules);
    }
    Ok(rules)
}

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
    fn picks_single_rules_once() {
        let data = ProjectCollector::default().finish();
        let picked = rules(
            &["phpunit".to_string()],
            &["flip-assert".to_string(), "get-mock-to-create-mock".to_string()],
            &data,
        )
        .expect("known rules");
        assert_eq!(picked.len(), PHPUNIT.len() + 1);
        assert_eq!(picked.last().map(|rule| rule.name()), Some("get-mock-to-create-mock"));
    }

    #[test]
    fn picks_a_single_rule_outside_any_set() {
        let data = ProjectCollector::default().finish();
        let picked = rules(&[], &["remove-useless-param-tag".to_string()], &data).expect("known rule");
        assert_eq!(
            picked.iter().map(|rule| rule.name()).collect::<Vec<_>>(),
            ["remove-useless-param-tag"]
        );
    }

    #[test]
    fn rejects_unknown_set() {
        let data = ProjectCollector::default().finish();
        assert!(rules(&["nope".to_string()], &[], &data).is_err());
        assert!(rules(&[], &["nope".to_string()], &data).is_err());
    }
}
