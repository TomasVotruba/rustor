//! Adds a `string` parameter type to an untyped private method parameter when
//! every `$this->method(...)` call traces its argument through scope to
//! `string`. Scalar parameter types require PHP 7.0+.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass};
use php_parser::version::Version;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::inferparam;
use rustor_base::rule::internal::methodparam::type_parameters;
use rustor_base::rule::internal::nodeutil::has_modifier_in;

/// Types string private method parameters traced through scope.
#[derive(Default)]
pub struct AddPrivateMethodInferredStringParamType {
    php_version: Option<Version>,
    treat_classes_as_final: bool,
    signatures: Option<Arc<Collector>>,
}

impl AddPrivateMethodInferredStringParamType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPrivateMethodInferredStringParamType {
            php_version,
            treat_classes_as_final: false,
            signatures: None,
        }
    }

    /// Reads the native return types of project functions from the signatures.
    pub fn with_signatures(mut self, signatures: Arc<Collector>) -> Self {
        self.signatures = Some(signatures);
        self
    }

    /// Honours Rector's treatClassesAsFinal(): every class that is not
    /// abstract counts as final.
    pub fn treat_classes_as_final(&mut self) {
        self.treat_classes_as_final = true;
    }

    fn treats_as_final(&self, class: &StmtClass<'_>) -> bool {
        self.treat_classes_as_final && !has_modifier_in(class.modifiers.as_deref(), "abstract")
    }
}

impl Rule for AddPrivateMethodInferredStringParamType {
    fn name(&self) -> &'static str {
        "add-private-method-inferred-string-param-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["private", "protected"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let inferred = Rc::new(Cell::new(false));
        type_parameters(context.arena, root, &|class| self.treats_as_final(class), &|class| {
            let infer = inferparam::inferrer(class, self.signatures.clone(), |type_name| type_name == "string");
            let inferred = Rc::clone(&inferred);
            Box::new(move |calls, index| {
                let type_name = infer(calls, index);
                inferred.set(inferred.get() || type_name.is_some());
                type_name
            })
        });
        inferred.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&AddPrivateMethodInferredStringParamType::default(), source, expected);
    }

    #[test]
    fn types_a_string_parameter_from_a_variable_assigned_a_string() {
        check(
            r"<?php
class Repository
{
    public function run()
    {
        $label = 'total';
        $this->handle($label);
    }

    private function handle($value)
    {
        return $value;
    }
}",
            r"<?php
class Repository
{
    public function run()
    {
        $label = 'total';
        $this->handle($label);
    }

    private function handle(string $value)
    {
        return $value;
    }
}",
        );
    }

    #[test]
    fn leaves_an_int_resolving_argument_to_the_int_float_rule() {
        let source = r"<?php
class Repository
{
    public function run()
    {
        $count = 5;
        $this->handle($count);
    }

    private function handle($value)
    {
        return $value;
    }
}";
        check(source, source);
    }

    #[test]
    fn skips_below_php70() {
        let source = r"<?php
class Repository
{
    public function run()
    {
        $label = 'total';
        $this->handle($label);
    }

    private function handle($value)
    {
        return $value;
    }
}";
        assert_rule(
            &AddPrivateMethodInferredStringParamType::new(Some(Version::new(5, 6))),
            source,
            source,
        );
    }

    #[test]
    fn types_a_string_parameter_from_interpolated_strings() {
        check(
            r#"<?php
class ComickBridge
{
    public function collectData($slug, $hid)
    {
        $this->getComick("comic/$slug");
        $this->getComick("chapter/{$hid}");
    }

    private function getComick($url)
    {
        return $url;
    }
}"#,
            r#"<?php
class ComickBridge
{
    public function collectData($slug, $hid)
    {
        $this->getComick("comic/$slug");
        $this->getComick("chapter/{$hid}");
    }

    private function getComick(string $url)
    {
        return $url;
    }
}"#,
        );
    }

    #[test]
    fn types_a_string_parameter_from_own_class_constants() {
        check(
            r"<?php
class MediaLibraryBridge
{
    const BAYERN2_ROOT_URI = 'https://example.com/bayern2';
    private const SWR1_ROOT_URI = 'https://example.com/swr1';

    public function collectData()
    {
        $this->collectFrom(self::BAYERN2_ROOT_URI);
        $this->collectFrom(MediaLibraryBridge::SWR1_ROOT_URI);
    }

    private function collectFrom($rootURI)
    {
        return $rootURI;
    }
}",
            r"<?php
class MediaLibraryBridge
{
    const BAYERN2_ROOT_URI = 'https://example.com/bayern2';
    private const SWR1_ROOT_URI = 'https://example.com/swr1';

    public function collectData()
    {
        $this->collectFrom(self::BAYERN2_ROOT_URI);
        $this->collectFrom(MediaLibraryBridge::SWR1_ROOT_URI);
    }

    private function collectFrom(string $rootURI)
    {
        return $rootURI;
    }
}",
        );
    }

    #[test]
    fn skips_a_late_static_or_foreign_constant() {
        let source = r"<?php
class MediaLibraryBridge
{
    const ROOT_URI = 'https://example.com';

    public function collectData()
    {
        $this->collectFrom(static::ROOT_URI);
        $this->collectFrom(Other::ROOT_URI);
    }

    private function collectFrom($rootURI)
    {
        return $rootURI;
    }
}";
        check(source, source);
    }

    /// symfony/symfony: FileProfilerStorage::createProfileFromData() passes the items of a foreach that overwrites
    /// its `string $token` parameter.
    #[test]
    fn skips_a_parameter_a_foreach_overwrites() {
        let source = r"<?php
final class Storage
{
    public function read(string $token)
    {
        return $this->doRead($token);
    }

    protected function create(string $token, array $data)
    {
        foreach ($data['children'] as $token) {
            $this->doRead($token);
        }
    }

    private function doRead($token)
    {
        return $token;
    }
}";
        check(source, source);
    }

    /// symfony/symfony: ProxyHelper::exportSignature() passes `$namespace` after writing it twice.
    #[test]
    fn types_a_parameter_from_the_last_write_of_a_local() {
        let source = r"<?php
final class Helper
{
    public function run(string $x, array $items, bool $flag)
    {
        $a = 5;
        $a = substr($x, 0, 1);
        $this->first($a);
        foreach ($items as $item) {
            $b = substr($x, 0, 1);
            $this->second($b);
            $b = 7;
        }
        $c = 1;
        while ($flag) {
            $this->third($c);
            $c = substr($x, 0, 1);
        }
    }

    private function first($value)
    {
    }

    private function second($value)
    {
    }

    private function third($value)
    {
    }
}";
        check(
            source,
            &source
                .replace("first($value)", "first(string $value)")
                .replace("second($value)", "second(string $value)"),
        );
    }
}
