# Parity with reco

Rules of reco (`rector/rule/`) and whether rustor has a port.

| Set | reco | ported | todo | % |
|---|---:|---:|---:|---:|
| core | 356 | 356 | 0 | 100 |
| types | 84 | 84 | 0 | 100 |
| phpunit | 109 | 109 | 0 | 100 |
| symfony | 144 | 36 | 108 | 25 |
| doctrine | 83 | 83 | 0 | 100 |
| downgrade | 97 | 24 | 73 | 24 |
| pest | 5 | 5 | 0 | 100 |
| **all** | 878 | 697 | 181 | 79 |

## Todo: symfony (108)

- change-string-collection-option-to-constant
- email-mode-to-constant
- empty-base-path-to-root
- enable-validation-attributes
- error-names-property-to-constant
- event-listener-to-event-subscriber
- event-subscriber-method-return-void
- event-subscriber-to-attribute
- form-builder-set-data-mapper
- form-type-get-parent
- form-type-instance-to-class-const
- from-service-public-to-defaults-public
- get-by-symfony-string-to-constructor-injection
- get-filters-and-functions-to-as-twig-attribute
- get-helper-controller-to-service
- get-nested-exceptions-to-get-wrapped-exceptions
- get-to-constructor-injection
- group-sequence-value-key-to-list
- import-map-config-reader-split-to-import-map-entry
- invokable-command-input-attribute
- kernel-test-case-container-property-deprecation
- lint-null-names-to-ignore-unknown-variables-flag
- load-validator-metadata-to-attribute
- logout-handler-to-logout-event-subscriber
- logout-success-handler-to-logout-event-subscriber
- magic-closure-twig-extension-to-native-methods
- masterminds-parser-to-native-parser
- max-length-symfony-form-option-to-attr
- merge-method-annotation-to-route-annotation
- merge-service-name-type
- message-handler-interface-to-attribute
- message-subscriber-interface-to-attribute
- narrow-event-dispatcher-autowiring-type
- narrow-json-streamer-autowiring-type
- narrow-rate-limiter-factory-autowiring-type
- nested-options-set-default-to-set-options
- param-and-env-attribute
- param-converter-attribute-to-map-entity-attribute
- param-type-from-route-required-regex
- parameter-bag-typed-get-method-call
- previous-admin-role-to-is-impersonator
- property-accessor-creation-boolean-to-flags
- property-path-mapper-to-data-mapper
- push-request-to-request-stack-constructor
- read-only-option-to-attribute
- redirect-to-route
- redispatch-message-to-transport-names-stamp
- reflection-extractor-enable-magic-call-extractor
- remove-annotated-classes-to-compile
- remove-browser-use-html5-parser-call
- remove-constructor-autowire-service
- remove-crawler-use-html5-parser-argument
- remove-csv-encoder-escape-char
- remove-erase-credentials
- remove-erase-credentials-from-authenticator-manager
- remove-firewall-dispatcher-argument
- remove-firewall-listener-dispatcher-argument
- remove-persistent-token-user-class-argument
- remove-remember-me-details-subclass-user-fqcn-param
- remove-remember-me-details-user-fqcn-argument
- remove-remember-me-token-secret-argument
- remove-schedule-dispatcher-argument
- remove-service-from-sensio-route
- remove-signing-serializer-message-types-argument
- remove-unused-request-param
- rename-copy-on-windows-option-to-follow-symlinks
- replace-sensio-route-annotation-with-symfony
- request-bag-property-assign-to-replace
- request-is-main
- request-query-to-map-query-parameter
- response-create-to-new
- response-return-type-controller-action
- response-status-code
- route-attribute-getter-to-property
- route-collection-builder-to-routing-configurator
- route-loader-interface-to-attribute
- route-requirement-string-to-constant
- schedule-with-to-add
- security-attribute-to-is-granted-attribute
- serializer-attribute-getter-to-property
- service-args-to-service-named-arg
- service-set-string-name-to-class-name
- service-setters-to-setters-autodiscovery
- service-tags-to-defaults-autoconfigure
- signalable-command-interface-return-type
- single-condition-security-attribute-to-is-granted
- split-and-security-attribute-to-is-granted
- string-cast-debug-response
- string-form-type-to-class
- symfony-event-dispatcher-parent-construct
- symfony-form-is-valid
- symfony-get-currency-bundle-method-calls-to-intl
- symfony-get-extended-types-return-array
- symfony-get-request
- symfony-make-dispatch-first-argument-event
- symfony-option-name
- symfony-parse-file
- symfony-root-node-tree-builder
- symfony-string-to-array-argument-process
- symfony-twig-bundle-filesystem-loader-to-twig
- symfony-var-dumper-test-trait-method-args
- symfony-web-link-string-relations-to-constants
- tagged-locator-to-autowire-locator
- translatable-message-string-cast-to-get-message
- twig-simple-function-and-filter
- url-generator-reference-type
- validator-builder-enable-annotation-mapping
- yaml-flags-to-constant

## Todo: downgrade (73)

- downgrade-dereferenceable-operation
- downgrade-enum-to-constant-list-class
- downgrade-final-property
- downgrade-final-property-promotion
- downgrade-finalize-public-class-constant
- downgrade-first-class-callable-syntax
- downgrade-flexible-heredoc-syntax
- downgrade-fread-fwrite-falsy-to-negation
- downgrade-hash-algorithm-xx-hash
- downgrade-instanceof-stringable
- downgrade-is-countable
- downgrade-is-enum
- downgrade-iterator-count-to-array
- downgrade-json-decode-null-associative-arg
- downgrade-json-validate
- downgrade-list-reference-assignment
- downgrade-match-to-switch
- downgrade-mixed-type-declaration
- downgrade-mixed-type-typed-property
- downgrade-named-argument
- downgrade-never-type-declaration
- downgrade-new-in-initializer
- downgrade-new-method-call-without-parentheses
- downgrade-non-capturing-catches
- downgrade-null-coalescing-operator
- downgrade-nullsafe-to-ternary-operator
- downgrade-number-format-no-fourth-arg
- downgrade-numeric-literal-separator
- downgrade-object-type-declaration
- downgrade-octal-number
- downgrade-php-token
- downgrade-php72-json-const
- downgrade-php73-json-const
- downgrade-php80-resource-return-to-object
- downgrade-php81-resource-return-to-object
- downgrade-pipe-operator
- downgrade-preg-unmatched-as-null-constant
- downgrade-previously-implemented-interface
- downgrade-proc-open-array-command-arg
- downgrade-property-promotion
- downgrade-pure-intersection-type
- downgrade-readonly-anonymous-class
- downgrade-readonly-class
- downgrade-readonly-property
- downgrade-recursive-directory-iterator-has-children
- downgrade-reflection-class-get-constants-filter
- downgrade-reflection-get-attributes
- downgrade-reflection-get-type
- downgrade-reflection-method-has-prototype
- downgrade-reflection-property-get-default-value
- downgrade-remove-return-type-from-clone
- downgrade-rounding-mode-enum
- downgrade-set-accessible-reflection-property
- downgrade-standalone-null-true-false-return-type
- downgrade-static-type-declaration
- downgrade-str-contains
- downgrade-str-ends-with
- downgrade-str-starts-with
- downgrade-stream-isatty
- downgrade-string-return-type-on-to-string
- downgrade-strip-tags-call-with-array
- downgrade-substr-falsy
- downgrade-throw-expr
- downgrade-trailing-commas-in-function-calls
- downgrade-trailing-commas-in-param-use
- downgrade-trailing-commas-in-unset
- downgrade-typed-class-const
- downgrade-typed-property
- downgrade-union-intersection
- downgrade-union-type-declaration
- downgrade-union-type-typed-property
- downgrade-void-cast
- set-cookie-options-array-to-arguments

## Sets

19 of reco's 29 sets exist in rustor. Rules of a missing set still run with `--rule`.
The `rector-<set>` mirrors of Rector's own sets are not ported either.

Missing: `carbon`, `code-quality`, `coding-style`, `downgrade-php72`, `early-return`, `enum-migration`, `php`, `psr-12`, `solid`, `types`.
