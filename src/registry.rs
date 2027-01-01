//! Every rule a set can name, built with the project-wide data some rules need.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use php_parser::ast::Node;
use php_parser::version::Version;
use rustor_base::servicemap::ServiceMap;

use crate::classresolver::Registry;
use crate::classsignature::Collector;
use crate::rector::Rule;
use crate::rule::core::add_readonly_private_property::ReflectionWriteCollector;
use crate::rule::core::*;
use crate::rule::doctrine;
use crate::rule::downgrade;
use crate::rule::internal::doctrine::ColumnCollector;
use crate::rule::internal::enumcollector::EnumCollector;
use crate::rule::internal::phpunit::DataProviderCollector;
use crate::rule::internal::{memberaccess, mock};
use crate::rule::pest::*;
use crate::rule::phpunit::add_does_not_perform_assertion_to_non_asserting_test::ParentCollector;
use crate::rule::phpunit::assert_equals_to_same::ConstantCollector;
use crate::rule::phpunit::*;
use crate::rule::symfony;

/// One kind of project-wide data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Data {
    Signatures,
    Parents,
    Constants,
    Providers,
    Registry,
    MethodCallNames,
    DoctrineColumns,
    Enums,
    Mocks,
    MemberAccesses,
    ReflectionWrites,
}

const DATA: [Data; 11] = [
    Data::Signatures,
    Data::Parents,
    Data::Constants,
    Data::Providers,
    Data::Registry,
    Data::MethodCallNames,
    Data::DoctrineColumns,
    Data::Enums,
    Data::Mocks,
    Data::MemberAccesses,
    Data::ReflectionWrites,
];

/// Rules that copy data out when built, so hold no reference to it.
const COPYING_RULES: [(&str, Data); 1] = [("add-readonly-private-property", Data::ReflectionWrites)];

/// The project-wide data a selection of rules uses, so the first pass collects only that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Needs(u16);

impl Needs {
    pub const ALL: Needs = Needs(u16::MAX);

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    fn has(self, data: Data) -> bool {
        self.0 & (1 << data as u16) != 0
    }

    fn with(self, data: Data) -> Needs {
        Needs(self.0 | (1 << data as u16))
    }
}

/// Project-wide data, collected from every file before the rules run.
pub struct ProjectCollector {
    needs: Needs,
    signatures: Collector,
    parents: ParentCollector,
    constants: ConstantCollector,
    providers: DataProviderCollector,
    registry: Registry,
    method_call_names: remove_empty_class_method::CallCollector,
    doctrine_columns: ColumnCollector,
    enums: EnumCollector,
    mocks: mock::Collector,
    member_accesses: memberaccess::Collector,
    reflection_writes: ReflectionWriteCollector,
    php_version: Option<Version>,
}

impl Default for ProjectCollector {
    fn default() -> Self {
        ProjectCollector::with_needs(Needs::ALL)
    }
}

impl ProjectCollector {
    /// Collects only the needed data, the rest stays empty.
    pub fn with_needs(needs: Needs) -> Self {
        ProjectCollector {
            needs,
            signatures: Collector::default(),
            parents: ParentCollector::default(),
            constants: ConstantCollector::default(),
            providers: DataProviderCollector::default(),
            registry: Registry::default(),
            method_call_names: remove_empty_class_method::CallCollector::default(),
            doctrine_columns: ColumnCollector::default(),
            enums: EnumCollector::default(),
            mocks: mock::Collector::default(),
            member_accesses: memberaccess::Collector::default(),
            reflection_writes: ReflectionWriteCollector::default(),
            php_version: None,
        }
    }

    /// Sets the lowest PHP version the project supports, rules that need a newer one do nothing.
    pub fn set_php_version(&mut self, php_version: Option<Version>) {
        self.php_version = php_version;
    }

    /// Reads the classes the project does not declare from the files Composer autoloads, on demand.
    pub fn autoload_vendor(&mut self, project_root: &Path) {
        if self.needs.has(Data::Signatures) {
            self.signatures.autoload_vendor(project_root);
        }
        if self.needs.has(Data::Registry) {
            self.registry.autoload_vendor(project_root);
        }
        if self.needs.has(Data::MemberAccesses) {
            self.member_accesses.autoload_vendor(project_root);
        }
    }

    /// Records the file at path, names resolved.
    pub fn collect(&mut self, path: &Path, root: &Node<'_>) {
        let needs = self.needs;
        if needs.has(Data::Signatures) {
            self.signatures.collect_file(path, root);
        }
        if needs.has(Data::Parents) {
            self.parents.collect(root);
        }
        if needs.has(Data::Constants) {
            self.constants.collect(root);
        }
        if needs.has(Data::Providers) {
            self.providers.collect(root);
        }
        if needs.has(Data::Registry) {
            self.registry.collect(root);
        }
        if needs.has(Data::MethodCallNames) {
            self.method_call_names.collect(root);
        }
        if needs.has(Data::DoctrineColumns) {
            self.doctrine_columns.collect(root);
        }
        if needs.has(Data::Enums) {
            self.enums.collect(root);
        }
        if needs.has(Data::Mocks) {
            self.mocks.collect(root);
        }
        if needs.has(Data::MemberAccesses) {
            self.member_accesses.collect(root);
        }
        if needs.has(Data::ReflectionWrites) {
            self.reflection_writes.collect(root);
        }
    }

    /// Folds in a collector of files that come after the ones collected here, as if collected here.
    pub fn merge(&mut self, other: ProjectCollector) {
        self.signatures.merge(other.signatures);
        self.parents.merge(other.parents);
        self.constants.merge(other.constants);
        self.providers.merge(other.providers);
        self.registry.merge(other.registry);
        self.method_call_names.merge(other.method_call_names);
        self.doctrine_columns.merge(other.doctrine_columns);
        self.enums.merge(other.enums);
        self.mocks.merge(other.mocks);
        self.member_accesses.merge(other.member_accesses);
        self.reflection_writes.merge(other.reflection_writes);
    }

    pub fn finish(mut self) -> ProjectData {
        let signatures = Arc::new(self.signatures);
        self.registry.set_signatures(Arc::clone(&signatures));
        ProjectData {
            signatures,
            parents: Arc::new(self.parents),
            constants: Arc::new(self.constants),
            providers: Arc::new(self.providers),
            registry: Arc::new(self.registry),
            method_call_names: Arc::new(self.method_call_names),
            doctrine_columns: Arc::new(self.doctrine_columns),
            enums: Arc::new(self.enums),
            mocks: Arc::new(self.mocks),
            member_accesses: Arc::new(self.member_accesses),
            reflection_writes: Arc::new(self.reflection_writes),
            php_version: self.php_version,
            service_map: None,
            treat_classes_as_final: false,
            reads: Default::default(),
        }
    }
}

/// The collected data, shared read-only by the rules. Each rule built from it holds what it uses.
pub struct ProjectData {
    signatures: Arc<Collector>,
    parents: Arc<ParentCollector>,
    constants: Arc<ConstantCollector>,
    providers: Arc<DataProviderCollector>,
    registry: Arc<Registry>,
    method_call_names: Arc<remove_empty_class_method::CallCollector>,
    doctrine_columns: Arc<ColumnCollector>,
    enums: Arc<EnumCollector>,
    mocks: Arc<mock::Collector>,
    member_accesses: Arc<memberaccess::Collector>,
    reflection_writes: Arc<ReflectionWriteCollector>,
    pub(crate) php_version: Option<Version>,
    /// The services of the dumped Symfony container rector.php names.
    service_map: Option<Arc<ServiceMap>>,
    /// Rector's `treatClassesAsFinal()`: every class that is not abstract counts as final.
    treat_classes_as_final: bool,
    /// How often each data was handed out, to check every rule holds what it reads.
    reads: [AtomicUsize; DATA.len()],
}

impl ProjectData {
    /// Replaces the PHP version, for rules built after it.
    pub fn set_php_version(&mut self, php_version: Option<Version>) {
        self.php_version = php_version;
    }

    pub fn set_service_map(&mut self, service_map: Option<Arc<ServiceMap>>) {
        self.service_map = service_map;
    }

    pub fn set_treat_classes_as_final(&mut self, treat_classes_as_final: bool) {
        self.treat_classes_as_final = treat_classes_as_final;
    }

    /// The data the rules built from this data still hold, so rules built the same way from collected data use
    /// no other.
    pub fn needs(&self, rules: &[Box<dyn Rule>]) -> Needs {
        let mut needs = Needs(0);
        for data in DATA {
            if self.held(data) > 0 {
                needs = needs.with(data);
            }
        }
        for (rule_name, data) in COPYING_RULES {
            if rules.iter().any(|rule| rule.name() == rule_name) {
                needs = needs.with(data);
            }
        }
        // the registry reads the signatures
        if needs.has(Data::Registry) {
            needs = needs.with(Data::Signatures);
        }
        needs
    }

    /// How many references to the data the rules hold.
    fn held(&self, data: Data) -> usize {
        let count = match data {
            // one more from the registry
            Data::Signatures => Arc::strong_count(&self.signatures) - 1,
            Data::Parents => Arc::strong_count(&self.parents),
            Data::Constants => Arc::strong_count(&self.constants),
            Data::Providers => Arc::strong_count(&self.providers),
            Data::Registry => Arc::strong_count(&self.registry),
            Data::MethodCallNames => Arc::strong_count(&self.method_call_names),
            Data::DoctrineColumns => Arc::strong_count(&self.doctrine_columns),
            Data::Enums => Arc::strong_count(&self.enums),
            Data::Mocks => Arc::strong_count(&self.mocks),
            Data::MemberAccesses => Arc::strong_count(&self.member_accesses),
            Data::ReflectionWrites => Arc::strong_count(&self.reflection_writes),
        };
        count - 1
    }

    fn read<T: ?Sized>(&self, data: Data, value: &Arc<T>) -> Arc<T> {
        self.reads[data as usize].fetch_add(1, Ordering::Relaxed);
        Arc::clone(value)
    }

    pub(crate) fn signatures(&self) -> Arc<Collector> {
        self.read(Data::Signatures, &self.signatures)
    }

    fn parents(&self) -> Arc<ParentCollector> {
        self.read(Data::Parents, &self.parents)
    }

    fn constants(&self) -> Arc<ConstantCollector> {
        self.read(Data::Constants, &self.constants)
    }

    fn providers(&self) -> Arc<DataProviderCollector> {
        self.read(Data::Providers, &self.providers)
    }

    pub(crate) fn registry(&self) -> Arc<Registry> {
        self.read(Data::Registry, &self.registry)
    }

    fn method_call_names(&self) -> Arc<remove_empty_class_method::CallCollector> {
        self.read(Data::MethodCallNames, &self.method_call_names)
    }

    fn doctrine_columns(&self) -> Arc<ColumnCollector> {
        self.read(Data::DoctrineColumns, &self.doctrine_columns)
    }

    pub(crate) fn enums(&self) -> Arc<EnumCollector> {
        self.read(Data::Enums, &self.enums)
    }

    fn mocks(&self) -> Arc<mock::Collector> {
        self.read(Data::Mocks, &self.mocks)
    }

    fn member_accesses(&self) -> Arc<memberaccess::Collector> {
        self.read(Data::MemberAccesses, &self.member_accesses)
    }

    fn reflection_writes(&self) -> Arc<ReflectionWriteCollector> {
        self.read(Data::ReflectionWrites, &self.reflection_writes)
    }
}

/// The rule, counting every class that is not abstract as final when rector.php asks for it.
macro_rules! treated_as_final {
    ($data:expr, $rule:expr) => {{
        let mut rule = $rule;
        if $data.treat_classes_as_final {
            rule.treat_classes_as_final();
        }
        rule
    }};
}

/// All phpunit rules, gated by the PHP version of the project. `annotation-with-value-to-attribute` is left out, as it does nothing
/// without configuration.
pub fn phpunit_rules(data: &ProjectData) -> Vec<Box<dyn Rule>> {
    vec![
        Box::new(add_method_mock_object_return_type::AddMethodMockObjectReturnType::with_registry(data.php_version, data.registry())),
        Box::new(add_private_property_setup_type::AddPrivatePropertySetupType::mock_object_with_registry(data.php_version, data.registry())),
        Box::new(add_does_not_perform_assertion_to_non_asserting_test::AddDoesNotPerformAssertionToNonAssertingTest::with_parents(data.php_version, data.parents())),
        Box::new(add_expects_to_with_call::AddExpectsToWithCall::default().with_class_registry(data.registry())),
        Box::new(add_instanceof_assert_for_nullable_argument::AddInstanceofAssertForNullableArgument::with_collector(data.signatures()).with_class_registry(data.registry())),
        Box::new(add_instanceof_assert_for_nullable_instance::AddInstanceofAssertForNullableInstance::with_collector(data.signatures()).with_class_registry(data.registry())),
        Box::new(add_intersection_param_to_mock_object_param::AddIntersectionParamToMockObjectParam::default().with_class_registry(data.registry())),
        Box::new(add_intersection_var_to_mock_object_property::AddIntersectionVarToMockObjectProperty::default().with_class_registry(data.registry())),
        Box::new(add_keys_exists_assert_for_key_use::AddKeysExistsAssertForKeyUse::default().with_class_registry(data.registry())),
        Box::new(add_param_type_from_depends::AddParamTypeFromDepends::default().with_class_registry(data.registry())),
        Box::new(add_prophecy_trait::AddProphecyTrait::default().with_class_registry(data.registry())),
        Box::new(add_return_type_to_depended::AddReturnTypeToDepended::with_signatures(data.signatures()).with_class_registry(data.registry())),
        Box::new(add_see_test_annotation::AddSeeTestAnnotation),
        Box::new(add_stub_intersection_var_to_stub_property::AddStubIntersectionVarToStubProperty::default().with_class_registry(data.registry())),
        Box::new(data.php_version.map_or_else(allow_mock_objects_for_data_provider::AllowMockObjectsForDataProvider::new, allow_mock_objects_for_data_provider::AllowMockObjectsForDataProvider::with_version).with_class_registry(data.registry())),
        Box::new(allow_mock_objects_where_parent_class::AllowMockObjectsWhereParentClass::new(data.php_version).with_class_registry(data.registry())),
        Box::new(any_matcher_to_new_any_invoked_count::AnyMatcherToNewAnyInvokedCount::default().with_class_registry(data.registry())),
        Box::new(assert_array_casted_object_to_assert_same::AssertArrayCastedObjectToAssertSame::default().with_class_registry(data.registry())),
        Box::new(assert_class_to_this_assert::AssertClassToThisAssert::default().with_class_registry(data.registry())),
        Box::new(assert_compare_on_countable_with_method_to_assert_count::AssertCompareOnCountableWithMethodToAssertCount::with_signatures(data.signatures()).with_class_registry(data.registry())),
        Box::new(assert_comparison_to_specific_method::AssertComparisonToSpecificMethod::default().with_class_registry(data.registry())),
        Box::new(assert_contains_only_method_call::AssertContainsOnlyMethodCall::default().with_class_registry(data.registry())),
        Box::new(assert_empty_nullable_object_to_assert_instanceof::AssertEmptyNullableObjectToAssertInstanceof::default().with_class_registry(data.registry())),
        Box::new(assert_equals_parameter_to_specific_methods_type::AssertEqualsParameterToSpecificMethodsType::default().with_class_registry(data.registry())),
        Box::new(assert_equals_to_same::AssertEqualsToSame::with_constants(data.constants()).with_signatures(data.signatures()).with_class_registry(data.registry())),
        Box::new(assert_false_strpos_to_contains::AssertFalseStrposToContains::default().with_class_registry(data.registry())),
        Box::new(assert_func_call_to_phpunit_assert::AssertFuncCallToPhpunitAssert::default().with_class_registry(data.registry())),
        Box::new(assert_instance_of_comparison::AssertInstanceOfComparison::default().with_class_registry(data.registry())),
        Box::new(assert_is_type_method_call::AssertIsTypeMethodCall),
        Box::new(assert_isset_to_specific_method::AssertIssetToSpecificMethod::default().with_class_registry(data.registry())),
        Box::new(assert_not_operator::AssertNotOperator::default().with_class_registry(data.registry())),
        Box::new(assert_regexp::AssertRegexp::default().with_class_registry(data.registry())),
        Box::new(assert_same_bool_null_to_specific_method::AssertSameBoolNullToSpecificMethod::default().with_class_registry(data.registry())),
        Box::new(assert_same_true_false_to_assert_true_false::AssertSameTrueFalseToAssertTrueFalse::default().with_class_registry(data.registry())),
        Box::new(assert_that_to_direct_assert::AssertThatToDirectAssert::default().with_class_registry(data.registry())),
        Box::new(assert_true_false_to_specific_method::AssertTrueFalseToSpecificMethod::default().with_class_registry(data.registry())),
        Box::new(bare_create_mock_assign_to_direct_use::BareCreateMockAssignToDirectUse::default().with_class_registry(data.registry())),
        Box::new(callback_single_assert_to_simpler::CallbackSingleAssertToSimpler::default().with_class_registry(data.registry())),
        Box::new(change_mock_object_return_union_to_intersection::ChangeMockObjectReturnUnionToIntersection::default().with_class_registry(data.registry())),
        Box::new(construct_class_method_to_set_up_test_case::ConstructClassMethodToSetUpTestCase { php_version: data.php_version }),
        Box::new(covers_annotation_to_attribute::CoversAnnotationToAttribute::with_collector(data.php_version, data.signatures()).with_class_registry(data.registry())),
        Box::new(covers_class_on_trait_to_covers_trait::CoversClassOnTraitToCoversTrait::with_registry(data.registry())),
        Box::new(create_stub_in_coalesce_arg::CreateStubInCoalesceArg::with_signatures(data.signatures()).with_class_registry(data.registry())),
        Box::new(create_stub_over_create_mock_arg::CreateStubOverCreateMockArg::with_collector(data.signatures()).with_class_registry(data.registry())),
        Box::new(create_stub_with_expects_to_create_mock::CreateStubWithExpectsToCreateMock::default().with_class_registry(data.registry())),
        Box::new(data_provider_annotation_to_attribute::DataProviderAnnotationToAttribute { php_version: data.php_version, class_registry: Some(data.registry()) }),
        Box::new(data_provider_annotation_to_codeception_attribute::DataProviderAnnotationToCodeceptionAttribute::with_registry(data.registry())),
        Box::new(data_provider_array_items_newlined::DataProviderArrayItemsNewlined::default().with_class_registry(data.registry())),
        Box::new(declare_strict_types_tests::DeclareStrictTypesTests::new(data.php_version).with_class_registry(data.registry())),
        Box::new(decorate_will_return_map_with_expects_mock::DecorateWillReturnMapWithExpectsMock::default().with_class_registry(data.registry())),
        Box::new(delegate_exception_arguments::DelegateExceptionArguments::default().with_class_registry(data.registry())),
        Box::new(depends_annotation_to_attribute::DependsAnnotationToAttribute::new(data.php_version).with_class_registry(data.registry())),
        Box::new(direct_instance_over_mock_arg::DirectInstanceOverMockArg::default().with_class_registry(data.registry())),
        Box::new(disable_argument_count_validation_for_shared_data_provider::DisableArgumentCountValidationForSharedDataProvider::default().with_class_registry(data.registry())),
        Box::new(entity_document_create_mock_to_direct_new::EntityDocumentCreateMockToDirectNew::with_collector(data.signatures()).with_class_registry(data.registry())),
        Box::new(exception_annotation_to_expect_exception::ExceptionAnnotationToExpectException::default().with_class_registry(data.registry())),
        Box::new(expects_param_to_mock_object::ExpectsParamToMockObject::default().with_class_registry(data.registry())),
        Box::new(explicit_mock_expects_call::ExplicitMockExpectsCall::default().with_class_registry(data.registry())),
        Box::new(explicit_php_error_api::ExplicitPhpErrorApi::default().with_class_registry(data.registry())),
        Box::new(expression_create_mock_to_create_stub::ExpressionCreateMockToCreateStub::with_collector(data.signatures()).with_class_registry(data.registry())),
        Box::new(flip_assert::FlipAssert::default().with_class_registry(data.registry())),
        Box::new(get_mock_builder_to_create_mock::GetMockBuilderToCreateMock::with_collector(data.signatures()).with_class_registry(data.registry())),
        Box::new(get_mock_for_abstract_class_to_get_mock::GetMockForAbstractClassToGetMock::with_collector(data.signatures()).with_class_registry(data.registry())),
        Box::new(get_mock_to_create_mock::GetMockToCreateMock::default().with_class_registry(data.registry())),
        Box::new(inline_stub_property_to_create_stub_method_call::InlineStubPropertyToCreateStubMethodCall::default().with_class_registry(data.registry())),
        Box::new(is_type_string_to_native_type_enum::IsTypeStringToNativeTypeEnum::default().with_signatures(data.signatures())),
        Box::new(match_assert_same_expected_type::MatchAssertSameExpectedType::default().with_class_registry(data.registry())),
        Box::new(merge_with_callable_and_will_return::MergeWithCallableAndWillReturn::default().with_class_registry(data.registry())),
        Box::new(mock_object_arg_create_stub_to_create_mock::MockObjectArgCreateStubToCreateMock::default().with_class_registry(data.registry())),
        Box::new(mock_object_var_to_stub::MockObjectVarToStub::default().with_class_registry(data.registry())),
        Box::new(named_argument_for_data_provider::NamedArgumentForDataProvider::default().with_class_registry(data.registry())),
        Box::new(narrow_identical_with_consecutive::NarrowIdenticalWithConsecutive::default().with_class_registry(data.registry())),
        Box::new(narrow_single_will_return_callback::NarrowSingleWillReturnCallback::default().with_class_registry(data.registry())),
        Box::new(narrow_unused_set_up_defined_property::NarrowUnusedSetUpDefinedProperty::default().with_class_registry(data.registry()).with_member_collector(data.member_accesses())),
        Box::new(no_setup_with_parent_call_override::NoSetupWithParentCallOverride::default().with_class_registry(data.registry())),
        Box::new(non_static_closure_for_invocation_matcher::NonStaticClosureForInvocationMatcher::default().with_class_registry(data.registry())),
        Box::new(parent_test_class_constructor::ParentTestClassConstructor::default().with_class_registry(data.registry())),
        Box::new(prefer_phpunit_self_call::PreferPhpunitSelfCall::default().with_class_registry(data.registry())),
        Box::new(prefer_phpunit_this_call::PreferPhpunitThisCall::default().with_class_registry(data.registry())),
        Box::new(prefer_tests_with_camel_case::PreferTestsWithCamelCase::default().with_class_registry(data.registry())),
        Box::new(prefer_tests_with_snake_case::PreferTestsWithSnakeCase::default().with_class_registry(data.registry())),
        Box::new(property_create_mock_to_create_stub::PropertyCreateMockToCreateStub::default().with_class_registry(data.registry())),
        Box::new(property_exists_without_assert::PropertyExistsWithoutAssert::default().with_class_registry(data.registry())),
        Box::new(public_data_provider_class_method::PublicDataProviderClassMethod::with_providers(data.providers()).with_class_registry(data.registry())),
        Box::new(remove_data_provider_test_prefix::RemoveDataProviderTestPrefix::with_registry(data.registry())),
        Box::new(remove_empty_test_method::RemoveEmptyTestMethod::default().with_class_registry(data.registry())),
        Box::new(remove_expect_any_from_mock::RemoveExpectAnyFromMock::default().with_class_registry(data.registry())),
        Box::new(remove_extra_data_provider_items::RemoveExtraDataProviderItems::with_providers(data.providers()).with_class_registry(data.registry())),
        Box::new(remove_never_used_mock_property::RemoveNeverUsedMockProperty::default().with_class_registry(data.registry())),
        Box::new(remove_override_final_construct_test_case::RemoveOverrideFinalConstructTestCase::default().with_class_registry(data.registry())),
        Box::new(remove_set_methods_method_call::RemoveSetMethodsMethodCall::with_collector(data.signatures()).with_class_registry(data.registry())),
        Box::new(remove_standalone_create_mock::RemoveStandaloneCreateMock::default().with_class_registry(data.registry())),
        Box::new(rename_private_method_taken_by_test_case::RenamePrivateMethodTakenByTestCase::default().with_class_registry(data.registry())),
        Box::new(replace_at_method_with_desired_matcher::ReplaceAtMethodWithDesiredMatcher::default().with_class_registry(data.registry())),
        Box::new(replace_test_annotation_with_prefixed_function::ReplaceTestAnnotationWithPrefixedFunction::default().with_class_registry(data.registry())),
        Box::new(requires_annotation_to_attribute::RequiresAnnotationToAttribute::new(data.php_version).with_class_registry(data.registry())),
        Box::new(scalar_argument_to_expected_param_type::ScalarArgumentToExpectedParamType::with_collector(data.signatures()).with_class_registry(data.registry())),
        Box::new(scenario_to_test_annotation::ScenarioToTestAnnotation::default().with_class_registry(data.registry())),
        Box::new(simpler_with_is_instance_of::SimplerWithIsInstanceOf::default().with_class_registry(data.registry())),
        Box::new(simplify_foreach_instance_of::SimplifyForeachInstanceOf::default().with_class_registry(data.registry())),
        Box::new(single_mock_property_type::SingleMockPropertyType::default().with_class_registry(data.registry())),
        Box::new(single_with_consecutive_to_with::SingleWithConsecutiveToWith::default().with_class_registry(data.registry())),
        Box::new(specific_assert_contains::SpecificAssertContains::default().with_class_registry(data.registry())),
        Box::new(specific_assert_contains_without_identity::SpecificAssertContainsWithoutIdentity::default().with_class_registry(data.registry())),
        Box::new(specific_assert_internal_type::SpecificAssertInternalType::default().with_class_registry(data.registry())),
        Box::new(static_data_provider_class_method::StaticDataProviderClassMethod::with_providers(data.providers()).with_class_registry(data.registry())),
        Box::new(test_listener_to_hooks::TestListenerToHooks),
        Box::new(test_with_annotation_to_attribute::TestWithAnnotationToAttribute::new(data.php_version).with_class_registry(data.registry())),
        Box::new(test_with_to_data_provider::TestWithToDataProvider::default().with_class_registry(data.registry())),
        Box::new(ticket_annotation_to_attribute::TicketAnnotationToAttribute::new(data.php_version).with_class_registry(data.registry())),
        Box::new(type_will_return_callable_arrow_function::TypeWillReturnCallableArrowFunction::with_collector(data.signatures()).with_class_registry(data.registry())),
        Box::new(use_specific_will_method::UseSpecificWillMethod::default().with_class_registry(data.registry())),
        Box::new(use_specific_with_method::UseSpecificWithMethod::default().with_class_registry(data.registry())),
        Box::new(void_method_with_callback_to_will_return_callback::VoidMethodWithCallbackToWillReturnCallback::with_collector(data.signatures()).with_class_registry(data.registry())),
        Box::new(will_return_callback_fallback_to_return_false::WillReturnCallbackFallbackToReturnFalse::default().with_class_registry(data.registry())),
        Box::new(with_callback_identical_to_standalone_asserts::WithCallbackIdenticalToStandaloneAsserts::default().with_class_registry(data.registry())),
        Box::new(with_consecutive::WithConsecutive::default().with_class_registry(data.registry())),
        Box::new(yield_data_provider::YieldDataProvider::default().with_class_registry(data.registry())),
    ]
}

/// The void and scalar return type rules, gated by the PHP version of the project.
pub fn return_type_rules(data: &ProjectData) -> Vec<Box<dyn Rule>> {
    let registry = || data.registry();
    let signatures = || data.signatures();
    vec![
        Box::new(data.php_version.map_or_else(
            add_private_method_bool_return_type::AddPrivateMethodBoolReturnType::new,
            add_private_method_bool_return_type::AddPrivateMethodBoolReturnType::with_version,
        )),
        Box::new(data.php_version.map_or_else(
            add_private_method_int_float_return_type::AddPrivateMethodIntFloatReturnType::new,
            add_private_method_int_float_return_type::AddPrivateMethodIntFloatReturnType::with_version,
        )),
        Box::new(add_private_method_string_return_type::AddPrivateMethodStringReturnType::new(data.php_version)),
        Box::new(add_private_method_void_return_type::AddPrivateMethodVoidReturnType::new(data.php_version)),
        Box::new(add_protected_method_void_return_type::AddProtectedMethodVoidReturnType::new(data.php_version)),
        Box::new(
            add_public_method_void_return_type::AddPublicMethodVoidReturnType::with_registry(
                data.php_version,
                registry(),
            ),
        ),
        Box::new(
            add_tests_void_return_type_where_no_return::AddTestsVoidReturnTypeWhereNoReturn::with_registry(
                data.php_version,
                registry(),
            ),
        ),
        Box::new(add_closure_void_return_type::AddClosureVoidReturnType::new(
            data.php_version,
        )),
        Box::new(add_function_void_return_type::AddFunctionVoidReturnType::new(
            data.php_version,
        )),
        Box::new(
            add_private_method_bool_return_type::AddPrivateMethodBoolReturnType::public_protected(
                data.php_version,
                Some(registry()),
            ),
        ),
        Box::new(
            add_private_method_int_float_return_type::AddPrivateMethodIntFloatReturnType::public_protected(
                data.php_version,
                Some(registry()),
            ),
        ),
        Box::new(
            add_private_method_string_return_type::AddPrivateMethodStringReturnType::new_public_protected(
                data.php_version,
                Some(registry()),
            ),
        ),
        Box::new(
            add_method_native_bool_call_return_type::AddMethodNativeBoolCallReturnType::with_registry(
                data.php_version,
                Some(registry()),
            ),
        ),
        Box::new(
            add_try_catch_bool_return_type::AddTryCatchBoolReturnType::with_registry(data.php_version, registry()),
        ),
        Box::new(
            add_method_strict_string_return_type::AddMethodStrictStringReturnType::with_registry(
                data.php_version,
                registry(),
            )
            .with_signatures(signatures()),
        ),
        Box::new(
            add_method_strict_numeric_return_type::AddMethodStrictNumericReturnType::with_registry(
                data.php_version,
                Some(registry()),
            )
            .with_signatures(signatures()),
        ),
    ]
}

/// The rules of the dead-code set, gated by the PHP version of the project.
pub fn dead_code_rules(data: &ProjectData) -> Vec<Box<dyn Rule>> {
    let registry = || data.registry();
    let member_accesses = || data.member_accesses();
    let signatures = || data.signatures();
    vec![
        Box::new(remove_unused_method_call_args::RemoveUnusedMethodCallArgs::with_registry(registry(), signatures())),
        Box::new(remove_unused_imports::RemoveUnusedImports),
        Box::new(inline_property_fetch_variable::InlinePropertyFetchVariable::new()),
        Box::new(remove_dead_initial_assign::RemoveDeadInitialAssign::new()),
        Box::new(remove_unused_foreach_key::RemoveUnusedForeachKey),
        Box::new(remove_self_assign::RemoveSelfAssign),
        Box::new(remove_unused_private_method::RemoveUnusedPrivateMethod),
        Box::new(remove_unused_private_class_constant::RemoveUnusedPrivateClassConstant),
        Box::new(remove_unused_private_property::RemoveUnusedPrivateProperty),
        Box::new(treated_as_final!(
            data,
            remove_empty_class_method::RemoveEmptyClassMethod::with_collectors(signatures(), data.method_call_names(),)
        )),
        Box::new(remove_construct_return_value::RemoveConstructReturnValue::new()),
        Box::new(remove_dead_loop::RemoveDeadLoop::new()),
        Box::new(remove_dead_if_block::RemoveDeadIfBlock::new()),
        Box::new(remove_unused_private_method_param::RemoveUnusedPrivateMethodParam),
        Box::new(
            remove_tests_overridden_private_method_param::RemoveTestsOverriddenPrivateMethodParam::with_registry(
                registry(),
            ),
        ),
        Box::new(remove_unused_promoted_property::RemoveUnusedPromotedProperty),
        Box::new(remove_unused_variable_assign::RemoveUnusedVariableAssign::with_collector(signatures())),
        Box::new(remove_unused_closure_use::RemoveUnusedClosureUse),
        Box::new(remove_duplicated_array_key::RemoveDuplicatedArrayKey::new()),
        Box::new(simplify_if_else_with_same_content::SimplifyIfElseWithSameContent),
        Box::new(remove_null_property_initialization::RemoveNullPropertyInitialization::new()),
        Box::new(remove_dead_statement::RemoveDeadStatement::with_collector(signatures())),
        Box::new(remove_dead_try_catch::RemoveDeadTryCatch::new()),
        Box::new(remove_and_true::RemoveAndTrue::new()),
        Box::new(direct_return::DirectReturn::new()),
        Box::new(remove_unreachable_statement::RemoveUnreachableStatement),
        Box::new(remove_dead_continue::RemoveDeadContinue),
        Box::new(remove_duplicated_case_in_switch::RemoveDuplicatedCaseInSwitch),
        Box::new(remove_double_assign::RemoveDoubleAssign::new()),
        Box::new(remove_parent_call_without_parent::RemoveParentCallWithoutParent::new()),
        Box::new(remove_unused_constructor_param::RemoveUnusedConstructorParam),
        Box::new(
            remove_unused_non_empty_array_before_foreach::RemoveUnusedNonEmptyArrayBeforeForeach::with_collector(
                signatures(),
            ),
        ),
        Box::new(remove_dead_condition_above_return::RemoveDeadConditionAboveReturn::new()),
        Box::new(remove_next_same_value_condition::RemoveNextSameValueCondition::new()),
        Box::new(remove_overridden_assign_before_if_else::RemoveOverriddenAssignBeforeIfElse::new()),
        Box::new(remove_concat_autocast::RemoveConcatAutocast::new()),
        Box::new(remove_useless_ternary::RemoveUselessTernary),
        Box::new(ternary_to_boolean_and::TernaryToBooleanAnd),
        Box::new(remove_dead_zero_and_one_operation::RemoveDeadZeroAndOneOperation::new()),
        Box::new(replace_block_to_its_stmts::ReplaceBlockToItsStmts),
        Box::new(remove_php_version_check::RemovePhpVersionCheck::with_version(
            data.php_version,
        )),
        Box::new(remove_condition_exact_return::RemoveConditionExactReturn::new()),
        Box::new(
            remove_recasting::RemoveRecasting::with_collector(data.php_version, signatures())
                .with_class_registry(data.registry()),
        ),
        Box::new(reduce_always_false_if_or::ReduceAlwaysFalseIfOr),
        Box::new(remove_always_true_if_condition::RemoveAlwaysTrueIfCondition::with_collector(signatures())),
        Box::new(remove_double_self_assign::RemoveDoubleSelfAssign),
        Box::new(remove_dead_instance_of::RemoveDeadInstanceOf::with_registry(registry())),
        Box::new(remove_typed_property_dead_instance_of::RemoveTypedPropertyDeadInstanceOf::with_registry(registry())),
        Box::new(treated_as_final!(
            data,
            remove_default_value_from_assigned_property::RemoveDefaultValueFromAssignedProperty::new()
        )),
        Box::new(remove_useless_assign_from_property_promotion::RemoveUselessAssignFromPropertyPromotion),
        Box::new(
            remove_argument_from_default_parent_call::RemoveArgumentFromDefaultParentCall::with_collector(signatures()),
        ),
        Box::new(
            remove_parent_delegating_class_method::RemoveParentDelegatingClassMethod::with_collector(
                signatures(),
                member_accesses(),
            ),
        ),
        Box::new(remove_dead_catch::RemoveDeadCatch::with_collector(signatures())),
        Box::new(remove_redundant_type_check::RemoveRedundantTypeCheck::new()),
        Box::new(remove_filter_var_on_exact_type::RemoveFilterVarOnExactType::new()),
        Box::new(remove_dead_instance_of_assert::RemoveDeadInstanceOfAssert::with_registry(registry())),
        Box::new(
            remove_refactor_duplicated_node_instance_check::RemoveRefactorDuplicatedNodeInstanceCheck::with_registry(
                registry(),
            ),
        ),
    ]
}

/// The Doctrine rules, gated by the PHP version of the project.
pub fn doctrine_rules(data: &ProjectData) -> Vec<Box<dyn Rule>> {
    let registry = || data.registry();
    let columns = || data.doctrine_columns();
    vec![
        Box::new(doctrine::add_annotation_to_repository::AddAnnotationToRepository),
        Box::new(doctrine::add_dependent_fixture_interface::AddDependentFixtureInterface::with_registry(registry())),
        Box::new(doctrine::add_get_reference_type::AddGetReferenceType::with_collector(
            Some(registry()),
            Some(data.signatures()),
        )),
        Box::new(doctrine::aggregation_builder_execute_to_get_aggregation::AggregationBuilderExecuteToGetAggregation::with_registry(registry())),
        Box::new(doctrine::arbitrary_join_with_to_on::ArbitraryJoinWithToOn::with_registry(registry())),
        Box::new(doctrine::array_dim_fetch_assign_to_add_collection_call::ArrayDimFetchAssignToAddCollectionCall::with_registry(registry())),
        Box::new(doctrine::array_map_on_collection_to_array::ArrayMapOnCollectionToArray::with_registry(registry())),
        Box::new(doctrine::array_merge_on_collection_to_array::ArrayMergeOnCollectionToArray::with_registry(registry())),
        Box::new(doctrine::array_offset_set_to_set_collection_call::ArrayOffsetSetToSetCollectionCall::with_registry(registry())),
        Box::new(doctrine::assert_null_on_collection_to_assert_empty::AssertNullOnCollectionToAssertEmpty::with_registry(registry())),
        Box::new(doctrine::assert_same_count_on_collection_to_assert_count::AssertSameCountOnCollectionToAssertCount::with_registry(registry())),
        Box::new(doctrine::cast_expr_to_string::CastExprToString::with_registry(registry())),
        Box::new(doctrine::change_composite_expression_add_multiple_with_with::ChangeCompositeExpressionAddMultipleWithWith::with_registry(registry())),
        Box::new(doctrine::collection_docblock_generic_type::CollectionDocblockGenericType::with_registry(registry())),
        Box::new(doctrine::collection_getter_native_type::CollectionGetterNativeType::with_registry(registry())),
        Box::new(doctrine::collection_param_type_setter_to_collection_property::CollectionParamTypeSetterToCollectionProperty::with_registry(registry())),
        Box::new(doctrine::collection_setter_param_native_type::CollectionSetterParamNativeType::with_registry(registry())),
        Box::new(doctrine::column_default_string_to_default_expression::ColumnDefaultStringToDefaultExpression),
        Box::new(doctrine::column_type_instance_to_type_name::ColumnTypeInstanceToTypeName),
        Box::new(doctrine::column_type_to_types_constant::ColumnTypeToTypesConstant),
        Box::new(doctrine::complete_param_docblock_from_setter_to_collection::CompleteParamDocblockFromSetterToCollection),
        Box::new(doctrine::complete_property_docblock_from_to_many::CompletePropertyDocblockFromToMany::with_columns(Some(registry()), columns())),
        Box::new(doctrine::complete_return_docblock_from_to_many::CompleteReturnDocblockFromToMany::with_columns(Some(registry()), columns())),
        Box::new(doctrine::correct_default_types_on_entity_property::CorrectDefaultTypesOnEntityProperty),
        Box::new(doctrine::criteria_first_result_null_to_zero::CriteriaFirstResultNullToZero::with_registry(registry())),
        Box::new(doctrine::criteria_order_to_sort_direction::CriteriaOrderToSortDirection::with_registry(registry())),
        Box::new(doctrine::criteria_ordering_constants_deprecation::CriteriaOrderingConstantsDeprecation::with_registry(registry())),
        Box::new(doctrine::current_on_collection_to_array::CurrentOnCollectionToArray::with_registry(registry())),
        Box::new(doctrine::date_interval_int_to_numeric_string::DateIntervalIntToNumericString::with_registry(registry())),
        Box::new(doctrine::default_collection_key::DefaultCollectionKey),
        Box::new(doctrine::empty_on_collection_to_is_empty_call::EmptyOnCollectionToIsEmptyCall::with_registry(registry())),
        Box::new(doctrine::entity_manager_create_to_constructor::EntityManagerCreateToConstructor::with_registry(registry())),
        Box::new(doctrine::event_subscriber_interface_to_attribute::EventSubscriberInterfaceToAttribute::new(data.php_version)),
        Box::new(doctrine::execute_query_params_to_bind_value::ExecuteQueryParamsToBindValue::with_registry(registry())),
        Box::new(doctrine::extract_array_arg_on_query_builder_select::ExtractArrayArgOnQueryBuilderSelect::with_registry(registry())),
        Box::new(doctrine::get_listeners_to_get_all_listeners::GetListenersToGetAllListeners::with_registry(registry())),
        Box::new(doctrine::id_generator_parent_to_interface::IdGeneratorParentToInterface),
        Box::new(doctrine::in_array_on_collection_to_contains_call::InArrayOnCollectionToContainsCall::with_registry(registry())),
        Box::new(doctrine::initialize_collection_in_constructor::InitializeCollectionInConstructor::with_registry(registry())),
        Box::new(doctrine::iterate_to_to_iterable::IterateToToIterable::with_registry(registry())),
        Box::new(doctrine::mapping_array_access_to_property_fetch::MappingArrayAccessToPropertyFetch::with_registry(registry())),
        Box::new(doctrine::mapping_type_deprecated_name::MappingTypeDeprecatedName),
        Box::new(doctrine::migrate_query_builder_reset_query_part::MigrateQueryBuilderResetQueryPart::with_registry(registry())),
        Box::new(doctrine::narrow_array_collection_to_collection::NarrowArrayCollectionToCollection::with_registry(registry())),
        Box::new(doctrine::narrow_param_union_to_collection::NarrowParamUnionToCollection),
        Box::new(doctrine::narrow_property_union_to_collection::NarrowPropertyUnionToCollection),
        Box::new(doctrine::narrow_return_union_to_collection::NarrowReturnUnionToCollection::with_registry(registry())),
        Box::new(doctrine::one_to_one_and_index_positional_args_to_named_args::OneToOneAndIndexPositionalArgsToNamedArgs),
        Box::new(doctrine::order_by_attribute_sort_direction::OrderByAttributeSortDirection),
        Box::new(doctrine::pdo_param_type_to_parameter_type::PdoParamTypeToParameterType::with_registry(registry())),
        Box::new(doctrine::platform_get_name_to_instanceof::PlatformGetNameToInstanceof::with_registry(registry())),
        Box::new(doctrine::query_builder_execute_to_execute_query_or_statement::QueryBuilderExecuteToExecuteQueryOrStatement::with_registry(registry())),
        Box::new(doctrine::query_builder_sort_direction::QueryBuilderSortDirection::with_registry(registry())),
        Box::new(doctrine::remove_assert_not_null_on_collection::RemoveAssertNotNullOnCollection::with_registry(registry())),
        Box::new(doctrine::remove_coalesce_assign_on_collection::RemoveCoalesceAssignOnCollection::with_registry(registry())),
        Box::new(doctrine::remove_collection_per_class_inheritance_type::RemoveCollectionPerClassInheritanceType),
        Box::new(doctrine::remove_if_collection_identical_to_null::RemoveIfCollectionIdenticalToNull::with_registry(registry())),
        Box::new(doctrine::remove_if_instanceof_collection::RemoveIfInstanceofCollection::with_registry(registry())),
        Box::new(doctrine::remove_is_array_on_collection::RemoveIsArrayOnCollection::with_registry(registry())),
        Box::new(doctrine::remove_new_array_collection_outside_constructor::RemoveNewArrayCollectionOutsideConstructor::with_registry(registry())),
        Box::new(doctrine::remove_new_array_collection_wrap::RemoveNewArrayCollectionWrap::with_registry(registry())),
        Box::new(doctrine::remove_no_op_configuration_method_call::RemoveNoOpConfigurationMethodCall::with_registry(registry())),
        Box::new(doctrine::remove_null_from_instantiated_array_collection_property::RemoveNullFromInstantiatedArrayCollectionProperty),
        Box::new(doctrine::remove_null_from_nullable_collection_type::RemoveNullFromNullableCollectionType::with_registry(registry())),
        Box::new(doctrine::remove_null_lock_mode_from_repository_find::RemoveNullLockModeFromRepositoryFind::with_registry(registry())),
        Box::new(doctrine::remove_nullable_from_primary_key_join_column::RemoveNullableFromPrimaryKeyJoinColumn),
        Box::new(doctrine::remove_nullsafe_on_collection::RemoveNullsafeOnCollection::with_registry(registry())),
        Box::new(doctrine::remove_proxy_configuration_method_call::RemoveProxyConfigurationMethodCall::with_registry(registry())),
        Box::new(doctrine::remove_useless_is_empty_assign::RemoveUselessIsEmptyAssign::with_registry(registry())),
        Box::new(doctrine::replace_fetch_all_method_call::ReplaceFetchAllMethodCall::with_registry(registry())),
        Box::new(doctrine::replace_lifecycle_event_args::ReplaceLifecycleEventArgs::with_collector(Some(registry()), Some(data.signatures()))),
        Box::new(doctrine::return_array_to_new_array_collection::ReturnArrayToNewArrayCollection),
        Box::new(doctrine::return_collection_docblock::ReturnCollectionDocblock),
        Box::new(doctrine::set_array_to_new_collection::SetArrayToNewCollection::with_registry(Some(registry()), Some(data.signatures()))),
        Box::new(doctrine::set_parameters_array_to_collection::SetParametersArrayToCollection::with_registry(registry())),
        Box::new(doctrine::split_delete_update_alias_arg::SplitDeleteUpdateAliasArg::with_registry(registry())),
        Box::new(doctrine::statement_execute_to_execute_query_or_execute_statement::StatementExecuteToExecuteQueryOrExecuteStatement::with_registry(registry())),
        Box::new(doctrine::transactional_to_wrap_in_transaction::TransactionalToWrapInTransaction::with_registry(registry())),
        Box::new(doctrine::typed_expression_to_expression_with_return_type::TypedExpressionToExpressionWithReturnType),
        Box::new(doctrine::typed_property_from_column_type::TypedPropertyFromColumnType::with_registry(data.php_version, Some(registry()))),
        Box::new(doctrine::typed_property_from_to_many_relation_type::TypedPropertyFromToManyRelationType::with_version(data.php_version)),
        Box::new(doctrine::typed_property_from_to_one_relation_type::TypedPropertyFromToOneRelationType::with_registry(data.php_version, Some(registry()))),
        Box::new(doctrine::use_result_cache_to_enable_result_cache::UseResultCacheToEnableResultCache::with_registry(registry())),
    ]
}

/// The Pest rules.
pub fn pest_rules(data: &ProjectData) -> Vec<Box<dyn Rule>> {
    vec![
        Box::new(pest_tap_to_defer::PestTapToDefer),
        Box::new(
            pest_expect_object_to_have_method_to_class::PestExpectObjectToHaveMethodToClass::with_registry(
                data.registry(),
            ),
        ),
        Box::new(pest_theme_to_printer::PestThemeToPrinter),
        Box::new(pest_uses_compact_to_printer_compact::PestUsesCompactToPrinterCompact),
        Box::new(pest_remove_covers_nothing::PestRemoveCoversNothing),
        Box::new(pest_assert_to_expect::PestAssertToExpect::with_project(
            data.signatures(),
            data.registry(),
        )),
        Box::new(pest_to_equal_to_to_be::PestToEqualToToBe::with_signatures(
            data.signatures(),
        )),
        Box::new(pest_expect_identical_to_to_be::PestExpectIdenticalToToBe),
        Box::new(pest_to_be_to_specific_matcher::PestToBeToSpecificMatcher),
        Box::new(pest_expect_type_check_to_matcher::PestExpectTypeCheckToMatcher::with_signatures(data.signatures())),
        Box::new(
            pest_expect_comparison_to_matcher::PestExpectComparisonToMatcher::with_project(
                data.signatures(),
                data.registry(),
            ),
        ),
        Box::new(pest_expect_range_to_between::PestExpectRangeToBetween::with_project(
            data.signatures(),
            data.registry(),
        )),
        Box::new(pest_expect_identical_or_to_be_in::PestExpectIdenticalOrToBeIn),
        Box::new(
            pest_expect_string_function_to_matcher::PestExpectStringFunctionToMatcher::with_signatures(
                data.signatures(),
            ),
        ),
        // before the count rule, to compare two counts with toHaveSameSize()
        Box::new(
            pest_expect_array_function_to_matcher::PestExpectArrayFunctionToMatcher::with_signatures(data.signatures()),
        ),
        Box::new(
            pest_expect_count_to_have_count::PestExpectCountToHaveCount::with_project(
                data.signatures(),
                data.registry(),
            ),
        ),
        Box::new(pest_simplify_bool_expectation::PestSimplifyBoolExpectation::with_signatures(data.signatures())),
        Box::new(pest_skip_os_family_to_skip_on_os::PestSkipOsFamilyToSkipOnOs),
        Box::new(
            pest_throws_if_not_to_throws_unless::PestThrowsIfNotToThrowsUnless::with_signatures(data.signatures()),
        ),
        Box::new(pest_expect_exception_to_throws::PestExpectExceptionToThrows::with_signatures(data.signatures())),
        Box::new(pest_uses_to_pest_extend::PestUsesToPestExtend::with_registry(
            data.registry(),
        )),
    ]
}

/// The Symfony rules, gated by the PHP version of the project, package-gated rules off.
pub fn symfony_rules(data: &ProjectData) -> Vec<Box<dyn Rule>> {
    let registry = || data.registry();
    let service_map = || data.service_map.clone();
    let signatures = || data.signatures();
    vec![
        Box::new(symfony::add_admin_recipients_provider_interface::AddAdminRecipientsProviderInterface::with_registry(registry())),
        Box::new(symfony::add_default_protocol_to_url_type::AddDefaultProtocolToUrlType::with_registry(registry())),
        Box::new(symfony::add_format_argument_to_ulid_is_valid::AddFormatArgumentToUlidIsValid),
        Box::new(symfony::add_get_supported_types_to_normalizer::AddGetSupportedTypesToNormalizer::with_registry(registry(), signatures())),
        Box::new(symfony::add_require_tld_to_url_constraint::AddRequireTldToUrlConstraint::new()),
        Box::new(symfony::add_violation_to_build_violation::AddViolationToBuildViolation::with_registry(registry())),
        Box::new(symfony::add_vote_argument_to_vote_on_attribute::AddVoteArgumentToVoteOnAttribute),
        // reco adds the command only for a project proven on symfony/framework-bundle 7.4 or later
        Box::new(symfony::application_add_to_add_command::ApplicationAddToAddCommand::with_registry(registry(), signatures(), false)),
        Box::new(symfony::argument_value_resolver_to_value_resolver::ArgumentValueResolverToValueResolver),
        Box::new(symfony::assert_same_response_code_with_debug_contents::AssertSameResponseCodeWithDebugContents::with_registry(registry(), signatures())),
        Box::new(symfony::authorization_checker_is_granted_extractor::AuthorizationCheckerIsGrantedExtractor::with_registry(registry())),
        Box::new(symfony::authorization_checker_to_access_decision_manager_in_voter::AuthorizationCheckerToAccessDecisionManagerInVoter::new()),
        Box::new(symfony::binary_file_response_create_to_new_instance::BinaryFileResponseCreateToNewInstance),
        Box::new(symfony::cacheable_supports_method_to_get_supported_types::CacheableSupportsMethodToGetSupportedTypes::new()),
        Box::new(symfony::change_collection_type_option_name_from_type_to_entry_type::ChangeCollectionTypeOptionNameFromTypeToEntryType::with_registry(registry())),
        Box::new(symfony::change_string_collection_option_to_constant::ChangeStringCollectionOptionToConstant::with_registry(registry())),
        Box::new(symfony::choice_list_to_choices_named_argument::ChoiceListToChoicesNamedArgument::new()),
        Box::new(symfony::command_configure_to_attribute::CommandConfigureToAttribute::with_registry(registry())),
        Box::new(symfony::command_constant_return_code::CommandConstantReturnCode::with_registry(registry())),
        Box::new(symfony::command_default_name_to_as_command_attribute::CommandDefaultNameToAsCommandAttribute::with_registry(registry())),
        Box::new(symfony::command_get_by_type_to_constructor_injection::CommandGetByTypeToConstructorInjection::with_version(registry(), None)),
        Box::new(symfony::command_help_to_attribute::CommandHelpToAttribute::with_registry(registry())),
        Box::new(symfony::command_property_to_attribute::CommandPropertyToAttribute::with_registry(registry())),
        Box::new(symfony::command_set_code_closure_types::CommandSetCodeClosureTypes::with_registry(registry())),
        Box::new(symfony::console_exception_to_error_event_constant::ConsoleExceptionToErrorEventConstant),
        Box::new(symfony::console_execute_return_int::ConsoleExecuteReturnInt::with_registry(registry(), signatures())),
        Box::new(symfony::constraint_options_to_named_arguments::ConstraintOptionsToNamedArguments),
        Box::new(symfony::canonical_response_header_name::CanonicalResponseHeaderName::with_project(registry(), signatures())),
        Box::new(symfony::constraint_url_option::ConstraintUrlOption::with_registry(registry())),
        Box::new(symfony::constraint_validator_validate_to_validate_in_context::ConstraintValidatorValidateToValidateInContext::with_registry(registry())),
        Box::new(symfony::container_builder_compile_env_argument::ContainerBuilderCompileEnvArgument::with_registry(registry())),
        Box::new(symfony::container_get_name_to_type_in_tests::ContainerGetNameToTypeInTests::new(Some(registry()), service_map())),
        Box::new(symfony::container_interface_service_to_service_container::ContainerInterfaceServiceToServiceContainer),
        Box::new(symfony::controller_get_by_type_to_constructor_injection::ControllerGetByTypeToConstructorInjection::with_version(registry(), None)),
        Box::new(symfony::convert_render_template_short_notation_to_bundle_syntax::ConvertRenderTemplateShortNotationToBundleSyntax::with_registry(registry())),
        Box::new(symfony::cookie_constructor_defaults::CookieConstructorDefaults::with_registry(registry())),
        Box::new(symfony::cookie_same_site_constant::CookieSameSiteConstant::with_registry(registry())),
        Box::new(symfony::definition_alias_set_private_to_set_public::DefinitionAliasSetPrivateToSetPublic::with_registry(registry())),
        Box::new(symfony::event_dispatcher_parent_construct::EventDispatcherParentConstruct::with_registry(Some(registry()))),
        Box::new(symfony::form_is_valid::FormIsValid::with_registry(Some(registry()))),
        Box::new(symfony::get_currency_bundle_method_calls_to_intl::GetCurrencyBundleMethodCallsToIntl::with_registry(registry())),
        Box::new(symfony::get_extended_types_return_array::GetExtendedTypesReturnArray::with_registry(registry())),
        Box::new(symfony::get_request::GetRequest::with_registry(registry())),
        Box::new(symfony::ip_version_to_constant::IpVersionToConstant::with_collector(signatures())),
        Box::new(symfony::make_dispatch_first_argument_event::MakeDispatchFirstArgumentEvent::with_registry(registry())),
        Box::new(symfony::option_name::OptionName::with_registry(registry())),
        Box::new(symfony::parse_file::ParseFile),
        Box::new(symfony::root_node_tree_builder::RootNodeTreeBuilder::with_registry(registry())),
        Box::new(symfony::string_cast_debug_response::StringCastDebugResponse::with_registry(registry())),
        // rustor reads no container dump yet, so only the core form type names are known
        Box::new(symfony::string_form_type_to_class::StringFormTypeToClass::with_registry(Some(registry()), service_map())),
        Box::new(symfony::string_to_array_argument_process::StringToArrayArgumentProcess::with_registry(registry())),
        Box::new(symfony::tagged_locator_to_autowire_locator::TaggedLocatorToAutowireLocator),
        Box::new(symfony::translatable_message_string_cast_to_get_message::TranslatableMessageStringCastToGetMessage::with_registry(registry())),
        Box::new(symfony::twig_bundle_filesystem_loader_to_twig::TwigBundleFilesystemLoaderToTwig::with_registry(registry())),
        Box::new(symfony::twig_simple_function_and_filter::TwigSimpleFunctionAndFilter::with_registry(registry())),
        Box::new(symfony::url_generator_reference_type::UrlGeneratorReferenceType::with_registry(registry())),
        Box::new(symfony::validator_builder_enable_annotation_mapping::ValidatorBuilderEnableAnnotationMapping::with_registry(registry())),
        Box::new(symfony::var_dumper_test_trait_method_args::VarDumperTestTraitMethodArgs::with_collector(Some(registry()), signatures())),
        Box::new(symfony::web_link_string_relations_to_constants::WebLinkStringRelationsToConstants::with_registry(registry())),
        Box::new(symfony::yaml_flags_to_constant::YamlFlagsToConstant),
        Box::new(symfony::remove_unused_request_param::RemoveUnusedRequestParam::with_registry(registry())),
        Box::new(symfony::rename_copy_on_windows_option_to_follow_symlinks::RenameCopyOnWindowsOptionToFollowSymlinks::with_registry(registry())),
        Box::new(symfony::replace_sensio_route_annotation_with_symfony::ReplaceSensioRouteAnnotationWithSymfony),
        Box::new(symfony::request_bag_property_assign_to_replace::RequestBagPropertyAssignToReplace::with_registry(registry())),
        Box::new(symfony::request_is_main::RequestIsMain::with_registry(registry())),
        Box::new(symfony::request_query_to_map_query_parameter::RequestQueryToMapQueryParameter::with_registry(data.php_version, registry())),
        Box::new(symfony::response_create_to_new::ResponseCreateToNew),
        Box::new(symfony::response_return_type_controller_action::ResponseReturnTypeControllerAction::with_registry(data.php_version, registry(), signatures())),
        Box::new(symfony::response_status_code::ResponseStatusCode::with_registry(registry(), signatures())),
        Box::new(symfony::route_attribute_getter_to_property::RouteAttributeGetterToProperty::with_registry(registry())),
        Box::new(symfony::route_collection_builder_to_routing_configurator::RouteCollectionBuilderToRoutingConfigurator::with_registry(registry())),
        Box::new(symfony::route_loader_interface_to_attribute::RouteLoaderInterfaceToAttribute),
        Box::new(symfony::route_requirement_string_to_constant::RouteRequirementStringToConstant),
        Box::new(symfony::schedule_with_to_add::ScheduleWithToAdd::with_registry(registry())),
        Box::new(symfony::security_attribute_to_is_granted_attribute::SecurityAttributeToIsGrantedAttribute),
        Box::new(symfony::serializer_attribute_getter_to_property::SerializerAttributeGetterToProperty::with_registry(registry())),
        Box::new(symfony::service_args_to_service_named_arg::ServiceArgsToServiceNamedArg::with_collector(signatures())),
        Box::new(symfony::service_set_string_name_to_class_name::ServiceSetStringNameToClassName::new(service_map())),
        Box::new(symfony::service_setters_to_setters_autodiscovery::ServiceSettersToSettersAutodiscovery::with_collector(signatures())),
        Box::new(symfony::service_tags_to_defaults_autoconfigure::ServiceTagsToDefaultsAutoconfigure),
        Box::new(symfony::signalable_command_interface_return_type::SignalableCommandInterfaceReturnType),
        Box::new(symfony::single_condition_security_attribute_to_is_granted::SingleConditionSecurityAttributeToIsGranted),
        Box::new(symfony::split_and_security_attribute_to_is_granted::SplitAndSecurityAttributeToIsGranted),
        Box::new(symfony::group_sequence_value_key_to_list::GroupSequenceValueKeyToList),
        Box::new(symfony::import_map_config_reader_split_to_import_map_entry::ImportMapConfigReaderSplitToImportMapEntry),
        Box::new(symfony::invokable_command_input_attribute::InvokableCommandInputAttribute),
        Box::new(symfony::kernel_test_case_container_property_deprecation::KernelTestCaseContainerPropertyDeprecation::with_registry(registry())),
        Box::new(symfony::lint_null_names_to_ignore_unknown_variables_flag::LintNullNamesToIgnoreUnknownVariablesFlag::with_collector(registry(), signatures())),
        // reco also loads the vendor validator constraints into the collector, rustor reads only project classes
        Box::new(symfony::load_validator_metadata_to_attribute::LoadValidatorMetadataToAttribute::with_collector(data.php_version, Some(signatures()))),
        Box::new(symfony::logout_handler_to_logout_event_subscriber::LogoutHandlerToLogoutEventSubscriber::new()),
        Box::new(symfony::logout_success_handler_to_logout_event_subscriber::LogoutSuccessHandlerToLogoutEventSubscriber::new()),
        Box::new(symfony::magic_closure_twig_extension_to_native_methods::MagicClosureTwigExtensionToNativeMethods::with_registry(data.php_version, registry())),
        Box::new(symfony::masterminds_parser_to_native_parser::MastermindsParserToNativeParser::with_version(data.php_version)),
        Box::new(symfony::max_length_symfony_form_option_to_attr::MaxLengthSymfonyFormOptionToAttr::with_registry(registry())),
        Box::new(symfony::merge_method_annotation_to_route_annotation::MergeMethodAnnotationToRouteAnnotation),
        Box::new(symfony::merge_service_name_type::MergeServiceNameType),
        // rustor reads no container dump yet, so only the interface path applies, not container-tagged handlers
        Box::new(symfony::message_handler_interface_to_attribute::MessageHandlerInterfaceToAttribute::with_registry(Some(registry()), service_map())),
        Box::new(symfony::message_subscriber_interface_to_attribute::MessageSubscriberInterfaceToAttribute::new()),
        Box::new(symfony::email_mode_to_constant::EmailModeToConstant),
        Box::new(symfony::empty_base_path_to_root::EmptyBasePathToRoot),
        Box::new(symfony::enable_validation_attributes::EnableValidationAttributes),
        Box::new(symfony::error_names_property_to_constant::ErrorNamesPropertyToConstant::with_registry(registry())),
        Box::new(symfony::event_listener_to_event_subscriber::EventListenerToEventSubscriber::new(data.php_version, Some(registry()), service_map())),
        Box::new(symfony::event_subscriber_method_return_void::EventSubscriberMethodReturnVoid::with_registry(registry(), signatures())),
        Box::new(symfony::event_subscriber_to_attribute::EventSubscriberToAttribute::with_registry(true, registry())),
        Box::new(symfony::form_builder_set_data_mapper::FormBuilderSetDataMapper::with_registry(registry())),
        Box::new(symfony::form_type_get_parent::FormTypeGetParent::with_registry(registry())),
        Box::new(symfony::form_type_instance_to_class_const::FormTypeInstanceToClassConst::with_registry(registry())),
        Box::new(symfony::from_service_public_to_defaults_public::FromServicePublicToDefaultsPublic),
        Box::new(symfony::get_by_symfony_string_to_constructor_injection::GetBySymfonyStringToConstructorInjection::with_version(registry(), None)),
        Box::new(symfony::get_filters_and_functions_to_as_twig_attribute::GetFiltersAndFunctionsToAsTwigAttribute::with_registry(registry())),
        Box::new(symfony::get_helper_controller_to_service::GetHelperControllerToService::with_version(data.php_version)),
        Box::new(symfony::get_nested_exceptions_to_get_wrapped_exceptions::GetNestedExceptionsToGetWrappedExceptions::with_registry(registry())),
        // rustor reads no container dump yet, so only `SomeService::class` lookups resolve
        Box::new(symfony::get_to_constructor_injection::GetToConstructorInjection::new(data.php_version, Some(registry()), service_map())),
        Box::new(symfony::narrow_event_dispatcher_autowiring_type::NarrowEventDispatcherAutowiringType::with_registry(registry())),
        Box::new(symfony::narrow_json_streamer_autowiring_type::NarrowJsonStreamerAutowiringType::with_registry(registry())),
        Box::new(symfony::narrow_rate_limiter_factory_autowiring_type::NarrowRateLimiterFactoryAutowiringType::with_registry(registry())),
        Box::new(symfony::nested_options_set_default_to_set_options::NestedOptionsSetDefaultToSetOptions::with_registry(registry())),
        Box::new(symfony::param_and_env_attribute::ParamAndEnvAttribute),
        Box::new(symfony::param_converter_attribute_to_map_entity_attribute::ParamConverterAttributeToMapEntityAttribute),
        Box::new(symfony::param_type_from_route_required_regex::ParamTypeFromRouteRequiredRegex::with_registry(registry())),
        Box::new(symfony::parameter_bag_typed_get_method_call::ParameterBagTypedGetMethodCall::with_registry(registry())),
        Box::new(symfony::previous_admin_role_to_is_impersonator::PreviousAdminRoleToIsImpersonator),
        Box::new(symfony::property_accessor_creation_boolean_to_flags::PropertyAccessorCreationBooleanToFlags),
        Box::new(symfony::property_path_mapper_to_data_mapper::PropertyPathMapperToDataMapper),
        Box::new(symfony::push_request_to_request_stack_constructor::PushRequestToRequestStackConstructor::default().with_class_registry(data.registry())),
        Box::new(symfony::read_only_option_to_attribute::ReadOnlyOptionToAttribute::with_registry(registry())),
        Box::new(symfony::redirect_to_route::RedirectToRoute::with_registry(registry())),
        Box::new(symfony::redispatch_message_to_transport_names_stamp::RedispatchMessageToTransportNamesStamp::with_registry(registry())),
        Box::new(symfony::reflection_extractor_enable_magic_call_extractor::ReflectionExtractorEnableMagicCallExtractor::with_registry(registry())),
        Box::new(symfony::remove_annotated_classes_to_compile::RemoveAnnotatedClassesToCompile::with_registry(registry())),
        Box::new(symfony::remove_browser_use_html5_parser_call::RemoveBrowserUseHtml5ParserCall::with_collector(data.php_version, registry(), signatures())),
        Box::new(symfony::remove_constructor_autowire_service::RemoveConstructorAutowireService::with_collector(signatures())),
        Box::new(symfony::remove_crawler_use_html5_parser_argument::RemoveCrawlerUseHtml5ParserArgument::with_version(data.php_version)),
        Box::new(symfony::remove_csv_encoder_escape_char::RemoveCsvEncoderEscapeChar::with_collector(registry(), signatures())),
        Box::new(symfony::remove_erase_credentials::RemoveEraseCredentials),
        Box::new(symfony::remove_erase_credentials_from_authenticator_manager::RemoveEraseCredentialsFromAuthenticatorManager),
        Box::new(symfony::remove_firewall_dispatcher_argument::RemoveFirewallDispatcherArgument),
        Box::new(symfony::remove_firewall_listener_dispatcher_argument::RemoveFirewallListenerDispatcherArgument),
        Box::new(symfony::remove_persistent_token_user_class_argument::RemovePersistentTokenUserClassArgument),
        Box::new(symfony::remove_remember_me_details_subclass_user_fqcn_param::RemoveRememberMeDetailsSubclassUserFqcnParam::with_registry(registry())),
        Box::new(symfony::remove_remember_me_details_user_fqcn_argument::RemoveRememberMeDetailsUserFqcnArgument::with_collector(registry(), signatures())),
        Box::new(symfony::remove_remember_me_token_secret_argument::RemoveRememberMeTokenSecretArgument),
        Box::new(symfony::remove_schedule_dispatcher_argument::RemoveScheduleDispatcherArgument),
        Box::new(symfony::remove_service_from_sensio_route::RemoveServiceFromSensioRoute),
        Box::new(symfony::remove_signing_serializer_message_types_argument::RemoveSigningSerializerMessageTypesArgument),
    ]
}

/// The downgrade rules, which rewrite newer PHP for an older version.
pub fn downgrade_rules(data: &ProjectData) -> Vec<Box<dyn Rule>> {
    let registry = || data.registry();
    let signatures = || data.signatures();
    vec![
        Box::new(
            downgrade::add_return_type_will_change_attribute::AddReturnTypeWillChangeAttribute::with_registry(
                registry(),
            ),
        ),
        Box::new(downgrade::arrow_function_to_anonymous_function::ArrowFunctionToAnonymousFunction),
        Box::new(downgrade::class_on_object_to_get_class::ClassOnObjectToGetClass),
        Box::new(downgrade::contravariant_argument_type::ContravariantArgumentType::with_collector(signatures())),
        Box::new(downgrade::covariant_return_type::CovariantReturnType::with_collector(
            signatures(),
        )),
        Box::new(downgrade::dom_node_child_nodes_foreach::DomNodeChildNodesForeach::with_registry(registry())),
        Box::new(downgrade::downgrade_abstract_private_method_in_trait::DowngradeAbstractPrivateMethodInTrait),
        Box::new(downgrade::downgrade_arbitrary_expressions_support::DowngradeArbitraryExpressionsSupport),
        Box::new(downgrade::downgrade_array_all::DowngradeArrayAll),
        Box::new(downgrade::downgrade_array_any::DowngradeArrayAny),
        Box::new(downgrade::downgrade_array_filter_nullable_callback::DowngradeArrayFilterNullableCallback),
        Box::new(downgrade::downgrade_array_find::DowngradeArrayFind),
        Box::new(downgrade::downgrade_array_find_key::DowngradeArrayFindKey),
        Box::new(downgrade::downgrade_array_first_last::DowngradeArrayFirstLast),
        Box::new(downgrade::downgrade_array_is_list::DowngradeArrayIsList),
        Box::new(downgrade::downgrade_array_key_first_last::DowngradeArrayKeyFirstLast),
        Box::new(downgrade::downgrade_array_merge_call_without_arguments::DowngradeArrayMergeCallWithoutArguments),
        Box::new(downgrade::downgrade_array_spread::DowngradeArraySpread::with_collector(
            signatures(),
        )),
        Box::new(downgrade::downgrade_arrow_function_never_return_type::DowngradeArrowFunctionNeverReturnType),
        Box::new(downgrade::downgrade_attribute_to_annotation::DowngradeAttributeToAnnotation::new()),
        Box::new(downgrade::downgrade_clamp::DowngradeClamp),
        Box::new(downgrade::downgrade_deprecated_attribute::DowngradeDeprecatedAttribute),
        Box::new(downgrade::downgrade_dereferenceable_operation::DowngradeDereferenceableOperation),
        Box::new(downgrade::downgrade_dynamic_class_const_fetch::DowngradeDynamicClassConstFetch),
        Box::new(downgrade::downgrade_exit_named_argument::DowngradeExitNamedArgument),
        Box::new(
            downgrade::downgrade_enum_to_constant_list_class::DowngradeEnumToConstantListClass::with_enums(data.enums()),
        ),
        Box::new(downgrade::downgrade_final_property::DowngradeFinalProperty),
        Box::new(downgrade::downgrade_final_property_promotion::DowngradeFinalPropertyPromotion),
        Box::new(downgrade::downgrade_finalize_public_class_constant::DowngradeFinalizePublicClassConstant),
        Box::new(downgrade::downgrade_first_class_callable_syntax::DowngradeFirstClassCallableSyntax),
        Box::new(downgrade::downgrade_flexible_heredoc_syntax::DowngradeFlexibleHeredocSyntax),
        Box::new(downgrade::downgrade_fread_fwrite_falsy_to_negation::DowngradeFreadFwriteFalsyToNegation),
        Box::new(downgrade::downgrade_hash_algorithm_xx_hash::DowngradeHashAlgorithmXxHash),
        Box::new(downgrade::downgrade_instanceof_stringable::DowngradeInstanceofStringable),
        Box::new(downgrade::downgrade_is_countable::DowngradeIsCountable),
        Box::new(downgrade::downgrade_is_enum::DowngradeIsEnum::with_registry(registry())),
        Box::new(
            downgrade::downgrade_iterator_count_to_array::DowngradeIteratorCountToArray,
        ),
        Box::new(downgrade::downgrade_json_decode_null_associative_arg::DowngradeJsonDecodeNullAssociativeArg),
        Box::new(downgrade::downgrade_json_validate::DowngradeJsonValidate),
        Box::new(downgrade::downgrade_list_reference_assignment::DowngradeListReferenceAssignment),
        Box::new(downgrade::downgrade_match_to_switch::DowngradeMatchToSwitch),
        Box::new(downgrade::downgrade_mixed_type_declaration::DowngradeMixedTypeDeclaration::with_registry(registry())),
        Box::new(downgrade::downgrade_mixed_type_typed_property::DowngradeMixedTypeTypedProperty),
        Box::new(downgrade::downgrade_named_argument::DowngradeNamedArgument::with_registry(registry(), signatures())),
        Box::new(
            downgrade::downgrade_never_type_declaration::DowngradeNeverTypeDeclaration::with_collector(signatures()),
        ),
        Box::new(downgrade::downgrade_new_in_initializer::DowngradeNewInInitializer),
        Box::new(downgrade::downgrade_new_method_call_without_parentheses::DowngradeNewMethodCallWithoutParentheses),
        Box::new(downgrade::downgrade_non_capturing_catches::DowngradeNonCapturingCatches),
        Box::new(downgrade::downgrade_null_coalescing_operator::DowngradeNullCoalescingOperator),
        Box::new(downgrade::downgrade_nullsafe_to_ternary_operator::DowngradeNullsafeToTernaryOperator),
        Box::new(downgrade::downgrade_number_format_no_fourth_arg::DowngradeNumberFormatNoFourthArg),
        Box::new(downgrade::downgrade_numeric_literal_separator::DowngradeNumericLiteralSeparator),
        Box::new(downgrade::downgrade_object_type_declaration::DowngradeObjectTypeDeclaration),
        Box::new(downgrade::downgrade_octal_number::DowngradeOctalNumber),
        Box::new(downgrade::downgrade_partial_function_application::DowngradePartialFunctionApplication),
        Box::new(downgrade::downgrade_php72_json_const::DowngradePhp72JsonConst),
        Box::new(downgrade::downgrade_php73_json_const::DowngradePhp73JsonConst),
        Box::new(downgrade::downgrade_php80_resource_return_to_object::DowngradePhp80ResourceReturnToObject),
        Box::new(downgrade::downgrade_php81_resource_return_to_object::DowngradePhp81ResourceReturnToObject),
        Box::new(downgrade::downgrade_php_token::DowngradePhpToken),
        Box::new(downgrade::downgrade_pipe_operator::DowngradePipeOperator),
        Box::new(downgrade::downgrade_preg_unmatched_as_null_constant::DowngradePregUnmatchedAsNullConstant),
        Box::new(
            downgrade::downgrade_previously_implemented_interface::DowngradePreviouslyImplementedInterface::with_registry(
                registry(),
            ),
        ),
        Box::new(downgrade::downgrade_proc_open_array_command_arg::DowngradeProcOpenArrayCommandArg),
        Box::new(downgrade::downgrade_property_promotion::DowngradePropertyPromotion),
        Box::new(downgrade::downgrade_pure_intersection_type::DowngradePureIntersectionType),
        Box::new(downgrade::downgrade_readonly_anonymous_class::DowngradeReadonlyAnonymousClass),
        Box::new(downgrade::downgrade_readonly_class::DowngradeReadonlyClass),
        Box::new(downgrade::downgrade_readonly_property::DowngradeReadonlyProperty),
        Box::new(
            downgrade::downgrade_recursive_directory_iterator_has_children::DowngradeRecursiveDirectoryIteratorHasChildren::with_registry(
                registry(),
            ),
        ),
        Box::new(
            downgrade::downgrade_reflection_class_get_constants_filter::DowngradeReflectionClassGetConstantsFilter::with_registry(
                registry(),
            ),
        ),
        Box::new(downgrade::downgrade_reflection_get_attributes::DowngradeReflectionGetAttributes::with_registry(
            registry(),
        )),
        Box::new(downgrade::downgrade_reflection_get_type::DowngradeReflectionGetType::with_registry(registry())),
        Box::new(
            downgrade::downgrade_reflection_method_has_prototype::DowngradeReflectionMethodHasPrototype::with_registry(
                registry(),
            ),
        ),
        Box::new(downgrade::downgrade_rounding_mode_enum::DowngradeRoundingModeEnum),
        Box::new(
            downgrade::downgrade_set_accessible_reflection_property::DowngradeSetAccessibleReflectionProperty::with_registry(
                registry(),
            ),
        ),
        Box::new(
            downgrade::downgrade_standalone_null_true_false_return_type::DowngradeStandaloneNullTrueFalseReturnType::with_collector(
                signatures(),
            ),
        ),
        Box::new(downgrade::downgrade_stream_isatty::DowngradeStreamIsatty),
        Box::new(downgrade::downgrade_trailing_commas_in_function_calls::DowngradeTrailingCommasInFunctionCalls),
        Box::new(downgrade::downgrade_trailing_commas_in_unset::DowngradeTrailingCommasInUnset),
        Box::new(downgrade::downgrade_typed_class_const::DowngradeTypedClassConst),
        Box::new(downgrade::downgrade_union_intersection::DowngradeUnionIntersection),
        Box::new(downgrade::downgrade_union_type_typed_property::DowngradeUnionTypeTypedProperty),
        Box::new(downgrade::downgrade_void_cast::DowngradeVoidCast),
        Box::new(downgrade::reflection_property_get_default_value::ReflectionPropertyGetDefaultValue::with_registry(
            registry(),
        )),
        Box::new(downgrade::remove_return_type_from_clone::RemoveReturnTypeFromClone),
        Box::new(downgrade::set_cookie_options_array_to_arguments::SetCookieOptionsArrayToArguments),
        Box::new(downgrade::static_type_declaration::StaticTypeDeclaration::with_collector(signatures())),
        Box::new(downgrade::str_contains::StrContains),
        Box::new(downgrade::str_ends_with::StrEndsWith),
        Box::new(downgrade::str_starts_with::StrStartsWith),
        Box::new(downgrade::string_return_type_on_to_string::StringReturnTypeOnToString::with_collector(signatures())),
        Box::new(downgrade::strip_tags_call_with_array::StripTagsCallWithArray),
        Box::new(downgrade::substr_falsy::SubstrFalsy),
        Box::new(downgrade::throw_expr::ThrowExpr),
        Box::new(downgrade::trailing_commas_in_param_use::TrailingCommasInParamUse),
        Box::new(downgrade::typed_property::TypedProperty),
        Box::new(downgrade::union_type_declaration::UnionTypeDeclaration::with_collector(
            registry(),
            signatures(),
        )),
    ]
}

/// Docblock cleanups, reco's dead-doc set, plus Rector's single-tag rules.
pub fn dead_doc_rules(data: &ProjectData) -> Vec<Box<dyn Rule>> {
    let registry = || data.registry();
    vec![
        Box::new(remove_redundant_tags::RemoveRedundantTags::with_registry(registry())),
        Box::new(remove_useless_var_tag::RemoveUselessVarTag::with_registry(registry())),
        Box::new(remove_redundant_tags::RemoveRedundantTags::with_registry(registry()).param_only()),
        Box::new(remove_redundant_tags::RemoveRedundantTags::with_registry(registry()).return_only()),
    ]
}

/// Every core rule no other function builds, gated by the PHP version of the project. Rules that do nothing without configuration
/// are left out.
pub fn core_rules(data: &ProjectData) -> Vec<Box<dyn Rule>> {
    use add_override_attribute_to_overridden_properties::AddOverrideAttributeToOverriddenProperties;
    use add_public_protected_method_array_literal_return_type::AddPublicProtectedMethodArrayLiteralReturnType;
    use add_public_protected_method_array_variable_return_type::AddPublicProtectedMethodArrayVariableReturnType;

    let registry = || data.registry();
    let signatures = || data.signatures();
    let mocks = || data.mocks();
    let member_accesses = || data.member_accesses();
    let constants = data.constants();
    let reflection_writes = data.reflection_writes();
    let project_constants: add_type_to_const::ConstantLookup =
        Arc::new(move |class_name, constant_name| constants.literal_type(class_name, constant_name));
    vec![
        Box::new(absolutize_require_and_include_path::AbsolutizeRequireAndIncludePath),
        Box::new(
            add_array_callback_closure_param_type::AddArrayCallbackClosureParamType::with_collector(
                data.php_version,
                signatures(),
            ),
        ),
        Box::new(
            add_array_callback_closure_param_type::AddArrayCallbackClosureParamType::narrow_nullable(data.php_version),
        ),
        Box::new(
            add_array_callback_closure_param_type::AddArrayCallbackClosureParamType::dim_fetch_with_collector(
                data.php_version,
                signatures(),
            ),
        ),
        Box::new(add_array_param_tag_from_callback::AddArrayParamTagFromCallback::new()),
        Box::new(add_array_return_tag_from_direct_array::AddArrayReturnTagFromDirectArray::with_registry(registry())),
        Box::new(
            add_arrow_function_return_type::AddArrowFunctionReturnType::with_collector(
                data.php_version,
                Some(signatures()),
            ),
        ),
        Box::new(
            add_behat_context_static_property_type::AddBehatContextStaticPropertyType::with_registry(
                data.php_version,
                registry(),
            ),
        ),
        Box::new(
            add_closure_iterable_method_call_param_type::AddClosureIterableMethodCallParamType::with_collector(
                data.php_version,
                Some(registry()),
                signatures(),
            ),
        ),
        Box::new(add_closure_never_return_type::AddClosureNeverReturnType::new(
            data.php_version,
        )),
        Box::new(
            add_closure_return_type::AddClosureReturnType::with_collector(data.php_version, Some(signatures()))
                .with_class_registry(data.registry()),
        ),
        Box::new(add_closure_variable_call_param_type::AddClosureVariableCallParamType::new()),
        Box::new(add_constant_visibility::AddConstantVisibility::new()),
        Box::new(add_csv_escape_argument::AddCsvEscapeArgument::new(data.php_version)),
        Box::new(
            add_data_provider_iterator_return_type::AddDataProviderIteratorReturnType::with_registry(
                data.php_version,
                registry(),
            ),
        ),
        Box::new(add_data_provider_param_type::AddDataProviderParamType::with_registry(
            data.php_version,
            registry(),
        )),
        Box::new(
            add_doctrine_repository_return_type::AddDoctrineRepositoryReturnType::with_registry(
                data.php_version,
                registry(),
            ),
        ),
        Box::new(add_foreach_var_tag_variable_name::AddForeachVarTagVariableName),
        Box::new(add_generator_return_type::AddGeneratorReturnType::with_registry(
            data.php_version,
            registry(),
        )),
        Box::new(add_getter_array_return_tag_from_property_var::AddGetterArrayReturnTagFromPropertyVar::new()),
        Box::new(add_jms_object_property_type::AddJmsObjectPropertyType::with_registry(
            data.php_version,
            registry(),
        )),
        Box::new(add_jms_scalar_property_type::AddJmsScalarPropertyType::with_registry(
            data.php_version,
            registry(),
        )),
        Box::new(add_magic_method_param_type::AddMagicMethodParamType::with_collector(
            data.php_version,
            signatures(),
        )),
        Box::new(add_method_fluent_return_type::AddMethodFluentReturnType::with_registry(
            data.php_version,
            registry(),
        )),
        Box::new(
            add_method_get_repository_return_type::AddMethodGetRepositoryReturnType::with_registry(
                data.php_version,
                registry(),
            ),
        ),
        Box::new(
            add_method_native_call_return_type::AddMethodNativeCallReturnType::with_registry(
                data.php_version,
                Some(registry()),
            )
            .with_signatures(signatures()),
        ),
        Box::new(
            add_method_nullable_return_type::AddMethodNullableReturnType::with_registry(
                data.php_version,
                Some(registry()),
            ),
        ),
        Box::new(
            add_method_property_param_type::AddMethodPropertyParamType::with_registry(data.php_version, registry()),
        ),
        Box::new(
            add_method_symfony_serializer_return_type::AddMethodSymfonySerializerReturnType::with_registry(
                data.php_version,
                registry(),
            ),
        ),
        Box::new(add_method_visibility::AddMethodVisibility::new()),
        Box::new(add_missing_property_var_tag::AddMissingPropertyVarTag),
        Box::new(
            add_name_to_argument::AddNameToArgument::boolean(data.php_version)
                .with_signatures(Some(signatures()), Some(registry())),
        ),
        Box::new(
            add_name_to_argument::AddNameToArgument::null(data.php_version)
                .with_signatures(Some(signatures()), Some(registry())),
        ),
        Box::new(AddOverrideAttributeToOverriddenProperties::with_registry(
            registry(),
            data.php_version,
        )),
        Box::new(add_param_array_doc_from_local_calls::AddParamArrayDocFromLocalCalls),
        Box::new(add_param_array_tag_from_dim_fetch::AddParamArrayTagFromDimFetch),
        Box::new(add_param_array_tag_from_reference_assign::AddParamArrayTagFromReferenceAssign),
        Box::new(add_param_from_parent_method::AddParamFromParentMethod::with_collector(
            signatures(),
        )),
        Box::new(add_param_type_spl_fixed_array::AddParamTypeSplFixedArray),
        Box::new(
            data.php_version
                .map_or_else(
                    add_private_method_array_literal_return_type::AddPrivateMethodArrayLiteralReturnType::new,
                    add_private_method_array_literal_return_type::AddPrivateMethodArrayLiteralReturnType::with_version,
                )
                .with_signatures(signatures()),
        ),
        Box::new(treated_as_final!(
            data,
            add_private_method_array_param_type::AddPrivateMethodArrayParamType::new(data.php_version)
        )),
        Box::new(
            add_private_method_array_variable_return_type::AddPrivateMethodArrayVariableReturnType::new(
                data.php_version,
            ),
        ),
        Box::new(treated_as_final!(
            data,
            add_private_method_bool_param_type::AddPrivateMethodBoolParamType::new(data.php_version,)
        )),
        Box::new(
            add_private_method_call_return_type::AddPrivateMethodCallReturnType::function(
                data.php_version,
                Some(signatures()),
            ),
        ),
        Box::new(
            add_private_method_call_return_type::AddPrivateMethodCallReturnType::public_protected(
                data.php_version,
                Some(registry()),
                Some(signatures()),
            ),
        ),
        Box::new(
            add_private_method_call_return_type::AddPrivateMethodCallReturnType::with_collector(
                data.php_version,
                signatures(),
            ),
        ),
        Box::new(add_private_method_cast_return_type::AddPrivateMethodCastReturnType::new(data.php_version)),
        Box::new(
            add_private_method_constant_return_type::AddPrivateMethodConstantReturnType::public_protected(
                data.php_version,
                Some(registry()),
            ),
        ),
        Box::new(data.php_version.map_or_else(
            add_private_method_constant_return_type::AddPrivateMethodConstantReturnType::new,
            add_private_method_constant_return_type::AddPrivateMethodConstantReturnType::with_version,
        )),
        Box::new(
            add_private_method_dim_fetch_array_param_type::AddPrivateMethodDimFetchArrayParamType::with_registry(
                data.php_version,
                registry(),
            ),
        ),
        Box::new(
            add_private_method_dim_fetch_key_param_type::AddPrivateMethodDimFetchKeyParamType::with_registry(
                data.php_version,
                registry(),
            ),
        ),
        Box::new(treated_as_final!(
            data,
            add_private_method_exact_class_param_type::AddPrivateMethodExactClassParamType::new(data.php_version)
        )),
        Box::new(
            add_private_method_exact_class_return_type::AddPrivateMethodExactClassReturnType::function(
                data.php_version,
            ),
        ),
        Box::new(
            add_private_method_exact_class_return_type::AddPrivateMethodExactClassReturnType::public_protected(
                data.php_version,
                Some(registry()),
            ),
        ),
        Box::new(
            add_private_method_exact_class_return_type::AddPrivateMethodExactClassReturnType::with_version(
                data.php_version,
            ),
        ),
        Box::new(treated_as_final!(
            data,
            add_private_method_inferred_array_param_type::AddPrivateMethodInferredArrayParamType::new(data.php_version)
                .with_signatures(data.signatures())
        )),
        Box::new(treated_as_final!(
            data,
            add_private_method_inferred_bool_param_type::AddPrivateMethodInferredBoolParamType::new(data.php_version)
                .with_signatures(data.signatures())
        )),
        Box::new(treated_as_final!(
            data,
            add_private_method_inferred_int_float_param_type::AddPrivateMethodInferredIntFloatParamType::new(
                data.php_version,
            )
            .with_signatures(data.signatures())
        )),
        Box::new(treated_as_final!(
            data,
            add_private_method_inferred_object_param_type::AddPrivateMethodInferredObjectParamType::new(
                data.php_version,
            )
            .with_signatures(data.signatures())
        )),
        Box::new(treated_as_final!(
            data,
            add_private_method_inferred_string_param_type::AddPrivateMethodInferredStringParamType::new(
                data.php_version,
            )
            .with_signatures(data.signatures())
        )),
        Box::new(treated_as_final!(
            data,
            add_private_method_int_float_param_type::AddPrivateMethodIntFloatParamType::new(data.php_version)
        )),
        Box::new(add_private_method_never_return_type::AddPrivateMethodNeverReturnType::new(data.php_version)),
        Box::new(
            add_private_method_never_return_type::AddPrivateMethodNeverReturnType::public_protected_with_registry(
                data.php_version,
                registry(),
            ),
        ),
        Box::new(add_private_method_never_return_type::AddPrivateMethodNeverReturnType::function(data.php_version)),
        Box::new(treated_as_final!(
            data,
            add_private_method_object_param_type::AddPrivateMethodObjectParamType::new(data.php_version)
        )),
        Box::new(add_private_method_object_return_type::AddPrivateMethodObjectReturnType::new(data.php_version)),
        Box::new(
            add_private_method_param_return_type::AddPrivateMethodParamReturnType::public_protected(
                data.php_version,
                Some(registry()),
            )
            .with_signatures(signatures()),
        ),
        Box::new(
            data.php_version
                .map_or_else(
                    add_private_method_param_return_type::AddPrivateMethodParamReturnType::new,
                    add_private_method_param_return_type::AddPrivateMethodParamReturnType::with_version,
                )
                .with_signatures(signatures()),
        ),
        Box::new(
            add_private_method_property_return_type::AddPrivateMethodPropertyReturnType::public_protected(
                data.php_version,
                Some(registry()),
            ),
        ),
        Box::new(data.php_version.map_or_else(
            add_private_method_property_return_type::AddPrivateMethodPropertyReturnType::new,
            add_private_method_property_return_type::AddPrivateMethodPropertyReturnType::with_version,
        )),
        Box::new(treated_as_final!(
            data,
            add_private_method_string_param_type::AddPrivateMethodStringParamType::new(data.php_version)
        )),
        Box::new(
            add_private_method_ternary_return_type::AddPrivateMethodTernaryReturnType::function(data.php_version)
                .with_signatures(signatures()),
        ),
        Box::new(
            add_private_method_ternary_return_type::AddPrivateMethodTernaryReturnType::public_protected(
                data.php_version,
                Some(registry()),
            )
            .with_signatures(signatures()),
        ),
        Box::new(
            add_private_method_ternary_return_type::AddPrivateMethodTernaryReturnType::with_version(data.php_version)
                .with_signatures(signatures()),
        ),
        Box::new(
            add_private_property_constructor_type::AddPrivatePropertyConstructorType::with_collector(
                data.php_version,
                Some(registry()),
                signatures(),
            ),
        ),
        Box::new(
            add_private_property_container_get_type::AddPrivatePropertyContainerGetType::with_registry(
                data.php_version,
                registry(),
            ),
        ),
        Box::new(
            add_private_property_docblock_setup_type::AddPrivatePropertyDocblockSetupType::with_registry(
                data.php_version,
                registry(),
            ),
        ),
        Box::new(
            add_private_property_get_repository_type::AddPrivatePropertyGetRepositoryType::with_registry(
                data.php_version,
                registry(),
            ),
        ),
        Box::new(
            add_private_property_setup_type::AddPrivatePropertySetupType::with_registry(data.php_version, registry()),
        ),
        Box::new(add_private_property_type::AddPrivatePropertyType::with_collector(
            data.php_version,
            Some(registry()),
            signatures(),
        )),
        Box::new(add_property_visibility::AddPropertyVisibility::new()),
        Box::new(
            add_function_array_literal_return_type::AddFunctionArrayLiteralReturnType::new(data.php_version)
                .with_signatures(signatures()),
        ),
        Box::new(AddPublicProtectedMethodArrayLiteralReturnType::with_registry(
            data.php_version,
            registry(),
        )),
        Box::new(AddPublicProtectedMethodArrayVariableReturnType::with_collector(
            data.php_version,
            Some(registry()),
            Some(signatures()),
        )),
        Box::new(
            add_public_protected_method_cast_return_type::AddPublicProtectedMethodCastReturnType::with_registry(
                data.php_version,
                registry(),
            ),
        ),
        Box::new(
            add_readonly_private_property::AddReadonlyPrivateProperty::with_registry(data.php_version, registry())
                .with_reflected_properties(reflection_writes.reflected().clone())
                .with_by_reference_functions(reflection_writes.by_reference_function_names().clone())
                .with_hydrated_classes(reflection_writes.hydrated_classes().clone())
                .with_collector(signatures()),
        ),
        Box::new(add_rector_refactor_param_tag::AddRectorRefactorParamTag::with_registry(
            registry(),
        )),
        Box::new(add_return_array_tag_for_common_object::AddReturnArrayTagForCommonObject::with_registry(registry())),
        Box::new(add_return_array_tag_for_json_decode::AddReturnArrayTagForJsonDecode),
        Box::new(add_return_array_tag_from_dim_assigned_object::AddReturnArrayTagFromDimAssignedObject),
        Box::new(
            add_return_type_from_parent_method::AddReturnTypeFromParentMethod::with_collector(
                data.php_version,
                signatures(),
            ),
        ),
        Box::new(add_scalar_array_return_tag_from_assigns::AddScalarArrayReturnTagFromAssigns),
        Box::new(treated_as_final!(
            data,
            add_type_to_const::AddTypeToConst::new(data.php_version)
                .with_project_constants(Arc::clone(&project_constants))
                .with_signatures(signatures())
        )),
        Box::new(
            add_union_return_type::AddUnionReturnType::with_registry(data.php_version, Some(registry()))
                .with_signatures(signatures()),
        ),
        Box::new(add_var_array_doc_from_constructor_param::AddVarArrayDocFromConstructorParam),
        Box::new(add_var_array_doc_from_dim_fetch_assign::AddVarArrayDocFromDimFetchAssign),
        Box::new(add_var_array_doc_from_getter_return::AddVarArrayDocFromGetterReturn),
        Box::new(add_var_array_doc_from_property_default::AddVarArrayDocFromPropertyDefault),
        Box::new(add_var_param_tag_variable_name::AddVarParamTagVariableName),
        Box::new(alternative_if_to_bracket::AlternativeIfToBracket),
        Box::new(and_assigns_to_separate_lines::AndAssignsToSeparateLines),
        Box::new(array_explicit_bool_compare::ArrayExplicitBoolCompare::new(signatures())),
        Box::new(array_filter_preg_match_to_bool::ArrayFilterPregMatchToBool),
        Box::new(array_first_last::ArrayFirstLast::new(data.php_version)),
        Box::new(array_key_exists_null_to_empty_string::ArrayKeyExistsNullToEmptyString::new(data.php_version)),
        Box::new(
            array_key_exists_on_property_to_property_exists::ArrayKeyExistsOnPropertyToPropertyExists::new(
                data.php_version,
            ),
        ),
        Box::new(array_key_exists_ternary_to_coalesce::ArrayKeyExistsTernaryToCoalesce::new(data.php_version)),
        Box::new(array_key_first_last::ArrayKeyFirstLast::new(data.php_version)),
        Box::new(array_keys_to_key_first_last::ArrayKeysToKeyFirstLast::new(
            data.php_version,
        )),
        Box::new(array_long_to_short::ArrayLongToShort),
        Box::new(array_merge_literals_to_array::ArrayMergeLiteralsToArray::new(
            data.php_version,
        )),
        Box::new(
            array_to_first_class_callable::ArrayToFirstClassCallable::with_collector(data.php_version, signatures()),
        ),
        Box::new(
            arrow_function_to_first_class_callable::ArrowFunctionToFirstClassCallable::with_collector(
                data.php_version,
                Some(signatures()),
            ),
        ),
        Box::new(backticks_to_shell_exec::BackticksToShellExec::new(data.php_version)),
        Box::new(binary_op_between_number_and_string::BinaryOpBetweenNumberAndString::new(data.php_version)),
        Box::new(boolean_not_identical_to_not_identical::BooleanNotIdenticalToNotIdentical),
        Box::new(break_not_in_loop_or_switch_to_return::BreakNotInLoopOrSwitchToReturn::new(data.php_version)),
        Box::new(
            call_user_func_array_to_variadic::CallUserFuncArrayToVariadic::with_registry(data.php_version, registry()),
        ),
        Box::new(call_user_func_to_method_call::CallUserFuncToMethodCall::with_registry(
            registry(),
        )),
        Box::new(call_user_method_to_call_user_func::CallUserMethodToCallUserFunc::new(
            data.php_version,
        )),
        Box::new(canonical_header_name::CanonicalHeaderName),
        Box::new(change_array_push_to_array_assign::ChangeArrayPushToArrayAssign::new()),
        Box::new(change_if_else_value_assign_to_early_return::ChangeIfElseValueAssignToEarlyReturn::new()),
        Box::new(chr_arg_modulo::ChrArgModulo::new(data.php_version)),
        Box::new(
            class_string_to_class_constant::ClassStringToClassConstant::with_registry_and_enums(
                data.php_version,
                registry(),
                data.enums() as Arc<dyn class_string_to_class_constant::EnumLookup>,
            ),
        ),
        Box::new(cleanup_unneeded_nullsafe_operator::CleanupUnneededNullsafeOperator::new(data.php_version)),
        Box::new(
            closure_from_callable_to_first_class_callable::ClosureFromCallableToFirstClassCallable::new(
                data.php_version,
            ),
        ),
        Box::new(closure_to_arrow_function::ClosureToArrowFunction::new(data.php_version)),
        Box::new(
            closure_to_first_class_callable::ClosureToFirstClassCallable::with_collector(
                data.php_version,
                Some(signatures()),
            ),
        ),
        Box::new(collection_generic_int_key::CollectionGenericIntKey),
        Box::new(colon_after_switch_case::ColonAfterSwitchCase::new(data.php_version)),
        Box::new(combine_host_port_ldap_uri::CombineHostPortLdapUri::new(
            data.php_version,
        )),
        Box::new(combined_assign::CombinedAssign::new()),
        Box::new(common_not_equal::CommonNotEqual),
        Box::new(compact_to_variables::CompactToVariables::new(data.php_version)),
        Box::new(complete_missing_if_else_bracket::CompleteMissingIfElseBracket),
        Box::new(
            consecutive_null_compare_returns_to_coalesce::ConsecutiveNullCompareReturnsToCoalesce::new(
                data.php_version,
            ),
        ),
        Box::new(consistent_implode::ConsistentImplode::new()),
        Box::new(constant_to_dynamic_class_const_fetch::ConstantToDynamicClassConstFetch::new(data.php_version)),
        Box::new(
            constructor_property_promotion::ConstructorPropertyPromotion::with_collector(
                data.php_version,
                signatures(),
            ),
        ),
        Box::new(
            constructor_readonly_assign_to_default::ConstructorReadonlyAssignToDefault {
                php_version: data.php_version,
            },
        ),
        Box::new(continue_to_break_in_switch::ContinueToBreakInSwitch::new(
            data.php_version,
        )),
        Box::new(convert_array_shape_docblock::ConvertArrayShapeDocblock),
        Box::new(treated_as_final!(
            data,
            convert_static_to_self::ConvertStaticToSelf::with_registry(registry())
        )),
        Box::new(correct_near_match_param_tag_name::CorrectNearMatchParamTagName),
        Box::new(correct_param_tag_name::CorrectParamTagName),
        Box::new(data.php_version.map_or_else(
            create_function_to_anonymous_function::CreateFunctionToAnonymousFunction::new,
            create_function_to_anonymous_function::CreateFunctionToAnonymousFunction::with_version,
        )),
        Box::new(curly_offset_to_square_bracket::CurlyOffsetToSquareBracket),
        Box::new(add_unit_string_arg_to_int::AddUnitStringArgToInt::with_registry(
            registry(),
        )),
        Box::new(diff_in_explicit_absolute_int::DiffInExplicitAbsoluteInt::with_registry(
            registry(),
        )),
        Box::new(format_localized_to_translated_format::FormatLocalizedToTranslatedFormat::with_registry(registry())),
        Box::new(
            null_array_offset_to_empty_string::NullArrayOffsetToEmptyString::with_registry(
                data.php_version,
                registry(),
            ),
        ),
        Box::new(date_func_call_to_carbon::DateFuncCallToCarbon),
        Box::new(date_time_instance_to_carbon::DateTimeInstanceToCarbon),
        Box::new(date_time_method_call_to_carbon::DateTimeMethodCallToCarbon),
        Box::new(dirname_dir_concat_to_direct_path::DirnameDirConcatToDirectPath),
        Box::new(dirname_file_constant_to_dir_constant::DirnameFileConstantToDirConstant::new(data.php_version)),
        Box::new(dollar_curly_to_curly_dollar::DollarCurlyToCurlyDollar::new()),
        Box::new(each_assign_to_key_current::EachAssignToKeyCurrent::new(
            data.php_version,
        )),
        Box::new(else_if_to_elseif::ElseIfToElseif),
        Box::new(empty_list::EmptyList::new(data.php_version)),
        Box::new(empty_string_to_array_for_append::EmptyStringToArrayForAppend::new(
            data.php_version,
        )),
        Box::new(ereg_to_preg::EregToPreg::new(data.php_version)),
        Box::new(exception_handler_param_to_throwable::ExceptionHandlerParamToThrowable::new(data.php_version)),
        Box::new(
            explicit_attribute_named_args::ExplicitAttributeNamedArgs::with_signatures(
                data.php_version,
                Some(registry()),
                Some(signatures()),
            ),
        ),
        Box::new(
            explicit_nullable_object_instance::ExplicitNullableObjectInstance::with_registry(registry(), signatures()),
        ),
        Box::new(data.php_version.map_or_else(
            explicit_nullable_param_type::ExplicitNullableParamType::new,
            explicit_nullable_param_type::ExplicitNullableParamType::with_version,
        )),
        Box::new(explicit_return_null::ExplicitReturnNull::with_collector(signatures())),
        Box::new(filesystem_iterator_skip_dots::FilesystemIteratorSkipDots::new(
            data.php_version,
        )),
        Box::new(filter_var_to_add_slashes::FilterVarToAddSlashes::new(data.php_version)),
        Box::new(final_private_to_private::FinalPrivateToPrivate::new(data.php_version)),
        Box::new(finalize_classes_without_children::FinalizeClassesWithoutChildren::with_registry(registry(), mocks())),
        Box::new(finalize_test_case_class::FinalizeTestCaseClass::with_registry(
            registry(),
            signatures(),
        )),
        Box::new(
            fix_class_case_sensitivity_var_docblock::FixClassCaseSensitivityVarDocblock::with_registry(registry()),
        ),
        Box::new(fix_docblock_tags::FixDocblockTags),
        Box::new(flip_negated_ternary_instanceof::FlipNegatedTernaryInstanceof),
        Box::new(
            data.php_version
                .map_or_else(
                    foreach_to_array_all::ForeachToArrayAll::new,
                    foreach_to_array_all::ForeachToArrayAll::with_version,
                )
                .with_signatures(signatures()),
        ),
        Box::new(
            data.php_version
                .map_or_else(
                    foreach_to_array_any::ForeachToArrayAny::new,
                    foreach_to_array_any::ForeachToArrayAny::with_version,
                )
                .with_signatures(signatures()),
        ),
        Box::new(
            data.php_version
                .map_or_else(
                    foreach_to_array_find::ForeachToArrayFind::new,
                    foreach_to_array_find::ForeachToArrayFind::with_version,
                )
                .with_signatures(signatures()),
        ),
        Box::new(
            data.php_version
                .map_or_else(
                    foreach_to_array_find_key::ForeachToArrayFindKey::new,
                    foreach_to_array_find_key::ForeachToArrayFindKey::with_version,
                )
                .with_signatures(signatures()),
        ),
        Box::new(foreach_to_in_array::ForeachToInArray::new()),
        Box::new(func_get_args_to_variadic_param::FuncGetArgsToVariadicParam::new(
            data.php_version,
        )),
        Box::new(get_called_class_to_self_class::GetCalledClassToSelfClass::new(
            data.php_version,
        )),
        Box::new(get_called_class_to_static_class::GetCalledClassToStaticClass::new(
            data.php_version,
        )),
        Box::new(get_class_on_null::GetClassOnNull::new(data.php_version)),
        Box::new(get_class_to_class_constant::GetClassToClassConstant::new(
            data.php_version,
        )),
        Box::new(get_class_without_args_to_self_class::GetClassWithoutArgsToSelfClass::new(data.php_version)),
        Box::new(get_debug_type::GetDebugType::new(data.php_version)),
        Box::new(get_headers_argument_format::GetHeadersArgumentFormat::new(
            data.php_version,
        )),
        Box::new(getter_call_to_property_fetch::GetterCallToPropertyFetch),
        Box::new(hebrevc_to_nl2br_hebrev::HebrevcToNl2brHebrev::new(data.php_version)),
        Box::new(data.php_version.map_or_else(
            http_vars_to_superglobals::HttpVarsToSuperglobals::new,
            http_vars_to_superglobals::HttpVarsToSuperglobals::with_version,
        )),
        Box::new(if_isset_to_coalescing::IfIssetToCoalescing::new(data.php_version)),
        Box::new(if_to_null_coalescing_assign::IfToNullCoalescingAssign::with_collector(
            data.php_version,
            data.signatures(),
        )),
        Box::new(data.php_version.map_or_else(
            if_to_spaceship::IfToSpaceship::new,
            if_to_spaceship::IfToSpaceship::with_version,
        )),
        Box::new(import_fully_qualified_names::ImportFullyQualifiedNames::with_registry(
            registry(),
        )),
        Box::new(inline_array_return_assign::InlineArrayReturnAssign),
        Box::new(inline_constructor_default_to_property::InlineConstructorDefaultToProperty),
        Box::new(inline_if_to_explicit_if::InlineIfToExplicitIf),
        Box::new(inline_is_a_instance_of::InlineIsAInstanceOf),
        Box::new(is_a_with_string_with_third_argument::IsAWithStringWithThirdArgument),
        Box::new(is_countable::IsCountable::new(data.php_version)),
        Box::new(is_iterable::IsIterable::new(data.php_version)),
        Box::new(data.php_version.map_or_else(
            isset_array_dim_ternary_to_null_coalesce::IssetArrayDimTernaryToNullCoalesce::new,
            isset_array_dim_ternary_to_null_coalesce::IssetArrayDimTernaryToNullCoalesce::with_version,
        )),
        Box::new(
            isset_on_property_object_to_property_exists::IssetOnPropertyObjectToPropertyExists::with_collector(
                signatures(),
            ),
        ),
        Box::new(data.php_version.map_or_else(
            isset_variable_ternary_to_null_coalesce::IssetVariableTernaryToNullCoalesce::new,
            isset_variable_ternary_to_null_coalesce::IssetVariableTernaryToNullCoalesce::with_version,
        )),
        Box::new(json_validate::JsonValidate::new(data.php_version)),
        Box::new(list_each_to_key_current::ListEachToKeyCurrent::new(data.php_version)),
        Box::new(list_long_to_short::ListLongToShort::new(data.php_version)),
        Box::new(list_split_string::ListSplitString::new(data.php_version)),
        Box::new(logical_to_boolean::LogicalToBoolean),
        Box::new(lowercase_cast::LowercaseCast),
        Box::new(lowercase_constants::LowercaseConstants),
        Box::new(lowercase_logical_operator::LowercaseLogicalOperator),
        Box::new(lowercase_type_keyword::LowercaseTypeKeyword),
        Box::new(magic_class_constant_to_self_class::MagicClassConstantToSelfClass::new(
            data.php_version,
        )),
        Box::new(
            make_inherited_method_access_same_as_parent::MakeInheritedMethodAccessSameAsParent::with_registry(
                registry(),
            ),
        ),
        Box::new(data.php_version.map_or_else(
            mb_strpos_to_str_contains::MbStrposToStrContains::new,
            mb_strpos_to_str_contains::MbStrposToStrContains::with_version,
        )),
        Box::new(mb_strrpos_encoding_argument_position::MbStrrposEncodingArgumentPosition::new(data.php_version)),
        Box::new(data.php_version.map_or_else(
            merge_identical_catch_blocks::MergeIdenticalCatchBlocks::new,
            merge_identical_catch_blocks::MergeIdenticalCatchBlocks::with_version,
        )),
        Box::new(merge_assign_and_coalesce_assign::MergeAssignAndCoalesceAssign),
        Box::new(merge_phpstan_doc_tag_into_native::MergePhpstanDocTagIntoNative),
        Box::new(min_max_to_clamp::MinMaxToClamp::new(data.php_version)),
        Box::new(mktime_without_args_to_time::MktimeWithoutArgsToTime::new(
            data.php_version,
        )),
        Box::new(money_format_to_number_format::MoneyFormatToNumberFormat::new(
            data.php_version,
        )),
        Box::new(move_param_tag_variable_before_description::MoveParamTagVariableBeforeDescription),
        Box::new(multi_dirname::MultiDirname::new(data.php_version)),
        Box::new(myclabs_class_to_enum::MyCLabsClassToEnum::with_registry(
            data.php_version,
            registry(),
        )),
        Box::new(
            myclabs_constructor_call_to_enum_from::MyCLabsConstructorCallToEnumFrom::with_registry(
                data.php_version,
                registry(),
            ),
        ),
        Box::new(
            myclabs_method_call_to_enum_const::MyCLabsMethodCallToEnumConst::with_registry(
                data.php_version,
                registry(),
            )
            .with_signatures(signatures()),
        ),
        Box::new(narrow_array_collection_union_return_tag::NarrowArrayCollectionUnionReturnTag),
        Box::new(narrow_bool_return_tag::NarrowBoolReturnTag),
        Box::new(narrow_nullable_return_type::NarrowNullableReturnType::with_collector(
            signatures(),
        )),
        Box::new(narrow_object_return_type::NarrowObjectReturnType::with_registry(
            data.php_version,
            Some(registry()),
        )),
        Box::new(native_bool_arg_to_bool::NativeBoolArgToBool),
        Box::new(negated_ands_to_positive_ors::NegatedAndsToPositiveOrs),
        Box::new(
            new_array_item_concat_assign_to_assign::NewArrayItemConcatAssignToAssign::with_collector(signatures()),
        ),
        Box::new(treated_as_final!(
            data,
            new_static_to_new_self::NewStaticToNewSelf::new()
        )),
        Box::new(new_without_parens::NewWithoutParens),
        Box::new(no_leading_import_slash::NoLeadingImportSlash),
        Box::new(null_coalesce_to_coalesce_assign::NullCoalesceToCoalesceAssign::new(
            data.php_version,
        )),
        Box::new(null_debug_info_return::NullDebugInfoReturn::new(data.php_version)),
        Box::new(data.php_version.map_or_else(
            null_to_strict_int_preg_split_limit_arg::NullToStrictIntPregSplitLimitArg::new,
            null_to_strict_int_preg_split_limit_arg::NullToStrictIntPregSplitLimitArg::with_version,
        )),
        Box::new(data.php_version.map_or_else(
            null_to_strict_string_func_call_arg::NullToStrictStringFuncCallArg::new,
            null_to_strict_string_func_call_arg::NullToStrictStringFuncCallArg::with_version,
        )),
        Box::new(nullable_union_docblock_type::NullableUnionDocblockType),
        Box::new(number_compare_to_max::NumberCompareToMax::new()),
        Box::new(one_use_per_line::OneUsePerLine::new()),
        Box::new(
            optional_parameters_after_required::OptionalParametersAfterRequired::with_registry(
                data.php_version,
                registry(),
            ),
        ),
        Box::new(data.php_version.map_or_else(
            ord_single_byte::OrdSingleByte::new,
            ord_single_byte::OrdSingleByte::with_version,
        )),
        Box::new(own_class_name_to_self::OwnClassNameToSelf),
        Box::new(own_class_type_to_self::OwnClassTypeToSelf),
        Box::new(parenthesize_nested_ternary::ParenthesizeNestedTernary {
            php_version: data.php_version,
        }),
        Box::new(parse_str_with_result_argument::ParseStrWithResultArgument::new(
            data.php_version,
        )),
        Box::new(
            php4_constructor_to_construct::Php4ConstructorToConstruct::with_registry(data.php_version, registry()),
        ),
        Box::new(pow_to_exp::PowToExp::new(data.php_version)),
        Box::new(data.php_version.map_or_else(
            preg_replace_e_modifier_to_callback::PregReplaceEModifierToCallback::new,
            preg_replace_e_modifier_to_callback::PregReplaceEModifierToCallback::with_version,
        )),
        Box::new(prepared_value_to_early_return::PreparedValueToEarlyReturn::new()),
        Box::new(
            privatize_final_class_protected_constants::PrivatizeFinalClassProtectedConstants::with_registry(
                registry(),
                member_accesses(),
            ),
        ),
        Box::new(
            privatize_final_class_protected_methods::PrivatizeFinalClassProtectedMethods::with_registry(
                registry(),
                mocks(),
                member_accesses(),
            ),
        ),
        Box::new(
            privatize_final_class_protected_properties::PrivatizeFinalClassProtectedProperties::with_registry(
                registry(),
                member_accesses(),
            ),
        ),
        Box::new(data.php_version.map_or_else(
            random_function::RandomFunction::new,
            random_function::RandomFunction::with_version,
        )),
        Box::new(readonly_anonymous_class::ReadonlyAnonymousClass::with_collector(
            data.php_version,
            signatures(),
        )),
        Box::new(
            readonly_class::ReadonlyClass::with_collector(data.php_version, signatures())
                .with_member_collector(data.member_accesses()),
        ),
        Box::new(reduce_multiple_default_switch::ReduceMultipleDefaultSwitch::new(
            data.php_version,
        )),
        Box::new(reflection_export_to_string_cast::ReflectionExportToStringCast::new(
            data.php_version,
        )),
        Box::new(reformat_docblocks::ReformatDocblocks),
        Box::new(regex_dash_escape::RegexDashEscape::new(data.php_version)),
        Box::new(remove_always_else::RemoveAlwaysElse::new()),
        Box::new(remove_call_time_pass_by_reference::RemoveCallTimePassByReference::new(
            data.php_version,
        )),
        Box::new(remove_class_over_scalar_tags::RemoveClassOverScalarTags),
        Box::new(remove_empty_docblock_opening_line::RemoveEmptyDocblockOpeningLine),
        Box::new(remove_extra_docblock_asterisk::RemoveExtraDocblockAsterisk),
        Box::new(remove_final_from_const::RemoveFinalFromConst),
        Box::new(remove_finfo_buffer_context_arg::RemoveFinfoBufferContextArg::new(
            data.php_version,
        )),
        Box::new(remove_magic_method_void_return_tag::RemoveMagicMethodVoidReturnTag::new()),
        Box::new(remove_mismatching_tags::RemoveMismatchingTags),
        Box::new(remove_mixed_tags_over_native_type::RemoveMixedTagsOverNativeType::new()),
        Box::new(remove_non_existing_var_tag::RemoveNonExistingVarTag::new()),
        Box::new(remove_null_tags::RemoveNullTags::new()),
        Box::new(remove_param_description_duplicate_name::RemoveParamDescriptionDuplicateName::new()),
        Box::new(remove_placeholder_docblock_tags::RemovePlaceholderDocblockTags),
        Box::new(
            remove_redundant_readonly_on_readonly_class::RemoveRedundantReadonlyOnReadonlyClass::new(data.php_version),
        ),
        Box::new(remove_reflection_set_accessible::RemoveReflectionSetAccessible::new(
            data.php_version,
        )),
        Box::new(remove_return_from_magic_set::RemoveReturnFromMagicSet),
        Box::new(remove_sole_value_sprintf::RemoveSoleValueSprintf),
        Box::new(remove_unnecessary_ternary::RemoveUnnecessaryTernary),
        Box::new(remove_unused_variable_in_catch::RemoveUnusedVariableInCatch::new(
            data.php_version,
        )),
        Box::new(remove_useless_alias_in_use_statement::RemoveUselessAliasInUseStatement),
        Box::new(remove_useless_comments::RemoveUselessComments),
        Box::new(remove_useless_readonly_tag::RemoveUselessReadonlyTag),
        Box::new(remove_useless_union_return_tag::RemoveUselessUnionReturnTag),
        Box::new(remove_zero_break_continue::RemoveZeroBreakContinue::new(
            data.php_version,
        )),
        Box::new(repeated_and_not_equal_to_not_in_array::RepeatedAndNotEqualToNotInArray::new()),
        Box::new(repeated_or_equal_to_in_array::RepeatedOrEqualToInArray::new()),
        Box::new(replace_constant_boolean_not::ReplaceConstantBooleanNot),
        Box::new(replace_multiple_boolean_not::ReplaceMultipleBooleanNot),
        Box::new(
            restore_default_null_to_nullable_property::RestoreDefaultNullToNullableProperty::new(data.php_version)
                .with_class_registry(data.registry()),
        ),
        Box::new(restore_include_path_to_ini_restore::RestoreIncludePathToIniRestore::new(data.php_version)),
        Box::new(
            return_static_docblock_to_native_static::ReturnStaticDocblockToNativeStatic::with_version(data.php_version),
        ),
        Box::new(rounding_mode_enum::RoundingModeEnum::new(data.php_version)),
        Box::new(safe_declare_strict_types::SafeDeclareStrictTypes::with_collector(
            data.php_version,
            signatures(),
        )),
        Box::new(sensitive_constant_name::SensitiveConstantName::new(data.php_version)),
        Box::new(sensitive_define::SensitiveDefine::new(data.php_version)),
        Box::new(set_cookie_options::SetCookieOptions::new(data.php_version)),
        Box::new(set_state_to_static::SetStateToStatic::new(data.php_version)),
        Box::new(short_scalar_cast::ShortScalarCast),
        Box::new(short_scalar_docblock_type::ShortScalarDocblockType),
        Box::new(simplify_array_search::SimplifyArraySearch),
        Box::new(simplify_bool_identical_true::SimplifyBoolIdenticalTrue),
        Box::new(simplify_conditions::SimplifyConditions),
        Box::new(simplify_de_morgan_binary::SimplifyDeMorganBinary),
        Box::new(data.php_version.map_or_else(
            simplify_empty_array_check::SimplifyEmptyArrayCheck::new,
            simplify_empty_array_check::SimplifyEmptyArrayCheck::with_version,
        )),
        Box::new(
            simplify_empty_check_on_empty_array::SimplifyEmptyCheckOnEmptyArray::with_collector(
                data.php_version,
                signatures(),
            ),
        ),
        Box::new(simplify_foreach_to_coalescing::SimplifyForeachToCoalescing::new()),
        Box::new(simplify_func_get_args_count::SimplifyFuncGetArgsCount),
        Box::new(simplify_if_not_null_return::SimplifyIfNotNullReturn),
        Box::new(simplify_if_nullable_return::SimplifyIfNullableReturn),
        Box::new(simplify_if_return_bool::SimplifyIfReturnBool::with_collector(
            signatures(),
        )),
        Box::new(simplify_in_array_values::SimplifyInArrayValues),
        Box::new(simplify_quote_escape::SimplifyQuoteEscape),
        Box::new(simplify_tautology_ternary::SimplifyTautologyTernary),
        Box::new(single_in_array_to_compare::SingleInArrayToCompare),
        Box::new(single_space_use_import::SingleSpaceUseImport),
        Box::new(singular_switch_to_if::SingularSwitchToIf),
        Box::new(sleep_to_serialize::SleepToSerialize::with_version(data.php_version)),
        Box::new(sort_attribute_named_args::SortAttributeNamedArgs::with_registry(
            registry(),
        )),
        Box::new(sort_call_like_named_args::SortCallLikeNamedArgs::with_version(
            data.php_version,
        )),
        Box::new(sort_use_imports::SortUseImports),
        Box::new(spatie_enum_class_to_enum::SpatieEnumClassToEnum::with_registry(
            data.php_version,
            registry(),
        )),
        Box::new(
            spatie_enum_method_call_to_enum_const::SpatieEnumMethodCallToEnumConst::with_registry(
                data.php_version,
                Some(registry()),
            ),
        ),
        Box::new(split_double_assign::SplitDoubleAssign),
        Box::new(split_grouped_class_constants::SplitGroupedClassConstants),
        Box::new(split_grouped_properties::SplitGroupedProperties),
        Box::new(static_to_self_on_final_class::StaticToSelfOnFinalClass::with_version(
            data.php_version,
        )),
        Box::new(strict_array_search::StrictArraySearch),
        Box::new(strict_in_array::StrictInArray::new(signatures(), data.enums())),
        Box::new(
            string_callable_to_first_class_callable::StringCallableToFirstClassCallable::with_version(data.php_version),
        ),
        Box::new(stringable_for_to_string::StringableForToString::with_collector(
            data.php_version,
            signatures(),
        )),
        Box::new(stringify_define::StringifyDefine::with_version(data.php_version)),
        Box::new(stringify_str_needles::StringifyStrNeedles::new(data.php_version)),
        Box::new(strings_assert_naked::StringsAssertNaked::with_version(data.php_version)),
        Box::new(strlen_zero_to_identical_empty_string::StrlenZeroToIdenticalEmptyString),
        Box::new(data.php_version.map_or_else(
            strpos_to_str_contains::StrposToStrContains::new,
            strpos_to_str_contains::StrposToStrContains::with_version,
        )),
        Box::new(data.php_version.map_or_else(
            strpos_to_str_starts_with::StrposToStrStartsWith::new,
            strpos_to_str_starts_with::StrposToStrStartsWith::with_version,
        )),
        Box::new(data.php_version.map_or_else(
            substr_to_str_ends_with::SubstrToStrEndsWith::new,
            substr_to_str_ends_with::SubstrToStrEndsWith::with_version,
        )),
        Box::new(data.php_version.map_or_else(
            switch_to_match::SwitchToMatch::new,
            switch_to_match::SwitchToMatch::with_version,
        )),
        Box::new(ternary_condition_variable_assignment::TernaryConditionVariableAssignment),
        Box::new(
            ternary_empty_array_dim_fetch_to_coalesce::TernaryEmptyArrayDimFetchToCoalesce::with_version(
                data.php_version,
            ),
        ),
        Box::new(ternary_implode_to_implode::TernaryImplodeToImplode),
        Box::new(ternary_to_elvis::TernaryToElvis::new(data.php_version)),
        Box::new(ternary_to_nullsafe::TernaryToNullsafe::with_collector(
            data.php_version,
            signatures(),
        )),
        Box::new(data.php_version.map_or_else(
            ternary_to_spaceship::TernaryToSpaceship::new,
            ternary_to_spaceship::TernaryToSpaceship::with_version,
        )),
        Box::new(
            this_call_on_static_method_to_static_call::ThisCallOnStaticMethodToStaticCall::with_version(
                data.php_version,
            )
            .with_class_registry(data.registry()),
        ),
        Box::new(this_class_to_static_class::ThisClassToStaticClass::new(
            data.php_version,
        )),
        Box::new(
            throw_with_previous_exception::ThrowWithPreviousException::with_collector(data.php_version, signatures()),
        ),
        Box::new(time_func_call_to_carbon::TimeFuncCallToCarbon),
        Box::new(unset_cast_to_null::UnsetCastToNull::new(data.php_version)),
        Box::new(unwrap_sprintf_one_argument::UnwrapSprintfOneArgument),
        Box::new(
            use_class_keyword_for_class_name_resolution::UseClassKeywordForClassNameResolution::with_registry(
                data.php_version,
                Some(registry()),
            ),
        ),
        Box::new(
            use_identical_over_equal_with_same_type::UseIdenticalOverEqualWithSameType::new(data.php_version)
                .with_project_constants(project_constants)
                .with_collector(signatures()),
        ),
        Box::new(data.php_version.map_or_else(
            utf8_decode_encode_to_mb_convert_encoding::Utf8DecodeEncodeToMbConvertEncoding::new,
            utf8_decode_encode_to_mb_convert_encoding::Utf8DecodeEncodeToMbConvertEncoding::with_version,
        )),
        Box::new(var_tag_above_method_to_param_return::VarTagAboveMethodToParamReturn),
        Box::new(
            variable_const_fetch_to_class_const_fetch::VariableConstFetchToClassConstFetch::with_collector(signatures()),
        ),
        Box::new(data.php_version.map_or_else(
            version_compare_func_call_argument::VersionCompareFuncCallArgument::new,
            version_compare_func_call_argument::VersionCompareFuncCallArgument::with_version,
        )),
        Box::new(version_compare_to_constant::VersionCompareToConstant::new(
            data.php_version,
        )),
        Box::new(data.php_version.map_or_else(
            wakeup_to_unserialize::WakeupToUnserialize::new,
            wakeup_to_unserialize::WakeupToUnserialize::with_version,
        )),
        Box::new(while_each_to_foreach::WhileEachToForeach::with_version(
            data.php_version,
        )),
        Box::new(widen_datetime_property_type::WidenDatetimePropertyType::new(
            data.php_version,
        )),
        Box::new(
            wrap_variable_variable_name_in_curly_braces::WrapVariableVariableNameInCurlyBraces::new(data.php_version),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_rule_holds_the_data_it_reads() {
        let data = ProjectCollector::default().finish();
        let rules = crate::set::all_rules(&data);
        for kind in DATA {
            let copied = COPYING_RULES.iter().filter(|(_, copied)| *copied == kind).count();
            assert_eq!(
                data.reads[kind as usize].load(Ordering::Relaxed),
                data.held(kind) + copied,
                "{kind:?} read by a rule that holds no reference to it, add it to COPYING_RULES"
            );
        }
        let names: Vec<&str> = rules.iter().map(|rule| rule.name()).collect();
        for (rule_name, _) in COPYING_RULES {
            assert!(names.contains(&rule_name), "{rule_name}");
        }
    }

    #[test]
    fn needs_only_the_data_of_the_chosen_rules() {
        let data = ProjectCollector::default().finish();
        let rules = crate::set::rules(&[], &["split-double-assign".to_string()], Vec::new(), &data).expect("rules");
        assert!(data.needs(&rules).is_empty());
        drop(rules);

        let rules =
            crate::set::rules(&[], &["add-readonly-private-property".to_string()], Vec::new(), &data).expect("rules");
        let needs = data.needs(&rules);
        assert!(needs.has(Data::ReflectionWrites) && needs.has(Data::Registry) && needs.has(Data::Signatures));
        assert!(!needs.has(Data::Mocks));
    }
}
