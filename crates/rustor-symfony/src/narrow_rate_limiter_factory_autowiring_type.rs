//! Retypes an autowired RateLimiterFactory, removed as a service type in Symfony 8.0, to RateLimiterFactoryInterface
//! when only create() is called on it.

use std::collections::HashSet;

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::symfony::{NarrowedType, narrow_autowired_parameters};

/// Each deprecated type and the one it narrows to.
const NARROWED: &[(&str, NarrowedType)] = &[(
    "Symfony\\Component\\RateLimiter\\RateLimiterFactory",
    NarrowedType {
        new_type: "Symfony\\Component\\RateLimiter\\RateLimiterFactoryInterface",
        method: "create",
    },
)];

/// Turns `__construct(private RateLimiterFactory $limiter)` into
/// `__construct(private \Symfony\Component\RateLimiter\RateLimiterFactoryInterface $limiter)`.
pub struct NarrowRateLimiterFactoryAutowiringType;

impl Rule for NarrowRateLimiterFactoryAutowiringType {
    fn name(&self) -> &'static str {
        "narrow-rate-limiter-factory-autowiring-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        narrow_autowired_parameters(context.arena, root, NARROWED, &HashSet::new());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::NarrowRateLimiterFactoryAutowiringType;
    use rustor_base::testing::assert_rule;

    #[test]
    fn narrows_a_factory_only_created_from() {
        assert_rule(
            &NarrowRateLimiterFactoryAutowiringType,
            "<?php
use Symfony\\Component\\RateLimiter\\RateLimiterFactory;
final class SomeService
{
    public function __construct(
        private RateLimiterFactory $anonymousApiLimiter
    ) {
    }

    public function run(string $ip): bool
    {
        $limiter = $this->anonymousApiLimiter->create($ip);

        return $limiter->consume()->isAccepted();
    }
}",
            "<?php
use Symfony\\Component\\RateLimiter\\RateLimiterFactory;
final class SomeService
{
    public function __construct(
        private \\Symfony\\Component\\RateLimiter\\RateLimiterFactoryInterface $anonymousApiLimiter
    ) {
    }

    public function run(string $ip): bool
    {
        $limiter = $this->anonymousApiLimiter->create($ip);

        return $limiter->consume()->isAccepted();
    }
}",
        );
    }

    #[test]
    fn leaves_a_factory_passed_elsewhere_untouched() {
        let source = "<?php
use Symfony\\Component\\RateLimiter\\RateLimiterFactory;
final class SomeService
{
    public function __construct(private RateLimiterFactory $apiLimiter)
    {
    }

    public function run(Registry $registry): void
    {
        $registry->add($this->apiLimiter);
    }
}";
        assert_rule(&NarrowRateLimiterFactoryAutowiringType, source, source);
    }

    #[test]
    fn leaves_a_promoted_property_in_a_class_using_a_trait_untouched() {
        let source = "<?php
use Symfony\\Component\\RateLimiter\\RateLimiterFactory;
final class SomeService
{
    use LimiterTrait;

    public function __construct(private RateLimiterFactory $apiLimiter)
    {
    }
}";
        assert_rule(&NarrowRateLimiterFactoryAutowiringType, source, source);
    }
}
