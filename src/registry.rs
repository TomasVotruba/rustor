//! Every rule a set can name, built with the project-wide data some rules need.

use std::sync::Arc;

use php_parser::ast::Node;

use crate::classresolver::Registry;
use crate::classsignature::Collector;
use crate::rector::Rule;
use crate::rule::core::*;
use crate::rule::doctrine;
use crate::rule::downgrade;
use crate::rule::internal::doctrine::ColumnCollector;
use crate::rule::internal::enumcollector::EnumCollector;
use crate::rule::internal::phpunit::DataProviderCollector;
use crate::rule::pest::*;
use crate::rule::phpunit::add_does_not_perform_assertion_to_non_asserting_test::ParentCollector;
use crate::rule::phpunit::assert_equals_to_same::ConstantCollector;
use crate::rule::phpunit::*;
use crate::rule::symfony;

/// Project-wide data, collected from every file before the rules run.
#[derive(Default)]
pub struct ProjectCollector {
    signatures: Collector,
    parents: ParentCollector,
    constants: ConstantCollector,
    providers: DataProviderCollector,
    registry: Registry,
    method_call_names: remove_empty_class_method::CallCollector,
    method_call_arguments: remove_unused_public_method_param::CallCollector,
    doctrine_columns: ColumnCollector,
    enums: EnumCollector,
}

impl ProjectCollector {
    /// Records one file, names resolved.
    pub fn collect(&mut self, root: &Node<'_>) {
        self.signatures.collect(root);
        self.parents.collect(root);
        self.constants.collect(root);
        self.providers.collect(root);
        self.registry.collect(root);
        self.method_call_names.collect(root);
        self.method_call_arguments.collect(root);
        self.doctrine_columns.collect(root);
        self.enums.collect(root);
    }

    pub fn finish(self) -> ProjectData {
        ProjectData {
            signatures: Arc::new(self.signatures),
            parents: Arc::new(self.parents),
            constants: Arc::new(self.constants),
            providers: Arc::new(self.providers),
            registry: Arc::new(self.registry),
            method_call_names: Arc::new(self.method_call_names),
            method_call_arguments: Arc::new(self.method_call_arguments),
            doctrine_columns: Arc::new(self.doctrine_columns),
            enums: Arc::new(self.enums),
        }
    }
}

/// The collected data, shared read-only by the rules.
pub struct ProjectData {
    signatures: Arc<Collector>,
    parents: Arc<ParentCollector>,
    constants: Arc<ConstantCollector>,
    providers: Arc<DataProviderCollector>,
    registry: Arc<Registry>,
    method_call_names: Arc<remove_empty_class_method::CallCollector>,
    method_call_arguments: Arc<remove_unused_public_method_param::CallCollector>,
    doctrine_columns: Arc<ColumnCollector>,
    enums: Arc<EnumCollector>,
}

/// All phpunit rules, PHP version unrestricted. `annotation-with-value-to-attribute` is left out, as it does nothing
/// without configuration.
pub fn phpunit_rules(data: &ProjectData) -> Vec<Box<dyn Rule>> {
    vec![
        Box::new(add_method_mock_object_return_type::AddMethodMockObjectReturnType::with_registry(None, Arc::clone(&data.registry))),
        Box::new(add_private_property_setup_type::AddPrivatePropertySetupType::mock_object_with_registry(None, Arc::clone(&data.registry))),
        Box::new(add_does_not_perform_assertion_to_non_asserting_test::AddDoesNotPerformAssertionToNonAssertingTest::with_parents(None, Arc::clone(&data.parents))),
        Box::new(add_instanceof_assert_for_nullable_argument::AddInstanceofAssertForNullableArgument),
        Box::new(add_instanceof_assert_for_nullable_instance::AddInstanceofAssertForNullableInstance::with_collector(Arc::clone(&data.signatures))),
        Box::new(add_intersection_param_to_mock_object_param::AddIntersectionParamToMockObjectParam),
        Box::new(add_intersection_var_to_mock_object_property::AddIntersectionVarToMockObjectProperty),
        Box::new(add_keys_exists_assert_for_key_use::AddKeysExistsAssertForKeyUse),
        Box::new(add_param_type_from_depends::AddParamTypeFromDepends),
        Box::new(add_prophecy_trait::AddProphecyTrait),
        Box::new(add_return_type_to_depended::AddReturnTypeToDepended),
        Box::new(add_see_test_annotation::AddSeeTestAnnotation),
        Box::new(add_stub_intersection_var_to_stub_property::AddStubIntersectionVarToStubProperty),
        Box::new(allow_mock_objects_for_data_provider::AllowMockObjectsForDataProvider::new()),
        Box::new(allow_mock_objects_where_parent_class::AllowMockObjectsWhereParentClass { php_version: None }),
        Box::new(any_matcher_to_new_any_invoked_count::AnyMatcherToNewAnyInvokedCount),
        Box::new(assert_array_casted_object_to_assert_same::AssertArrayCastedObjectToAssertSame),
        Box::new(assert_class_to_this_assert::AssertClassToThisAssert),
        Box::new(assert_compare_on_countable_with_method_to_assert_count::AssertCompareOnCountableWithMethodToAssertCount),
        Box::new(assert_comparison_to_specific_method::AssertComparisonToSpecificMethod),
        Box::new(assert_contains_only_method_call::AssertContainsOnlyMethodCall),
        Box::new(assert_empty_nullable_object_to_assert_instanceof::AssertEmptyNullableObjectToAssertInstanceof),
        Box::new(assert_equals_float_to_equals_with_delta::AssertEqualsFloatToEqualsWithDelta { php_version: None }),
        Box::new(assert_equals_parameter_to_specific_methods_type::AssertEqualsParameterToSpecificMethodsType),
        Box::new(assert_equals_to_same::AssertEqualsToSame::with_constants(Arc::clone(&data.constants))),
        Box::new(assert_false_strpos_to_contains::AssertFalseStrposToContains),
        Box::new(assert_func_call_to_phpunit_assert::AssertFuncCallToPhpunitAssert),
        Box::new(assert_instance_of_comparison::AssertInstanceOfComparison),
        Box::new(assert_is_type_method_call::AssertIsTypeMethodCall),
        Box::new(assert_isset_to_specific_method::AssertIssetToSpecificMethod),
        Box::new(assert_not_operator::AssertNotOperator),
        Box::new(assert_regexp::AssertRegexp),
        Box::new(assert_same_bool_null_to_specific_method::AssertSameBoolNullToSpecificMethod),
        Box::new(assert_same_true_false_to_assert_true_false::AssertSameTrueFalseToAssertTrueFalse),
        Box::new(assert_that_to_direct_assert::AssertThatToDirectAssert),
        Box::new(assert_true_false_to_specific_method::AssertTrueFalseToSpecificMethod),
        Box::new(bare_create_mock_assign_to_direct_use::BareCreateMockAssignToDirectUse),
        Box::new(callback_single_assert_to_simpler::CallbackSingleAssertToSimpler),
        Box::new(change_mock_object_return_union_to_intersection::ChangeMockObjectReturnUnionToIntersection),
        Box::new(construct_class_method_to_set_up_test_case::ConstructClassMethodToSetUpTestCase { php_version: None }),
        Box::new(covers_annotation_to_attribute::CoversAnnotationToAttribute::with_collector(None, Arc::clone(&data.signatures))),
        Box::new(create_stub_in_coalesce_arg::CreateStubInCoalesceArg::with_signatures(Arc::clone(&data.signatures))),
        Box::new(create_stub_over_create_mock_arg::CreateStubOverCreateMockArg::with_collector(Arc::clone(&data.signatures))),
        Box::new(data_provider_annotation_to_attribute::DataProviderAnnotationToAttribute { php_version: None }),
        Box::new(data_provider_array_items_newlined::DataProviderArrayItemsNewlined),
        Box::new(declare_strict_types_tests::DeclareStrictTypesTests { php_version: None }),
        Box::new(decorate_will_return_map_with_expects_mock::DecorateWillReturnMapWithExpectsMock),
        Box::new(delegate_exception_arguments::DelegateExceptionArguments),
        Box::new(depends_annotation_to_attribute::DependsAnnotationToAttribute::new(None)),
        Box::new(direct_instance_over_mock_arg::DirectInstanceOverMockArg),
        Box::new(entity_document_create_mock_to_direct_new::EntityDocumentCreateMockToDirectNew::with_collector(Arc::clone(&data.signatures))),
        Box::new(exception_annotation_to_expect_exception::ExceptionAnnotationToExpectException),
        Box::new(expects_param_to_mock_object::ExpectsParamToMockObject),
        Box::new(explicit_mock_expects_call::ExplicitMockExpectsCall),
        Box::new(explicit_php_error_api::ExplicitPhpErrorApi),
        Box::new(expression_create_mock_to_create_stub::ExpressionCreateMockToCreateStub),
        Box::new(flip_assert::FlipAssert),
        Box::new(get_mock_builder_to_create_mock::GetMockBuilderToCreateMock),
        Box::new(get_mock_to_create_mock::GetMockToCreateMock),
        Box::new(inline_stub_property_to_create_stub_method_call::InlineStubPropertyToCreateStubMethodCall),
        Box::new(match_assert_same_expected_type::MatchAssertSameExpectedType),
        Box::new(merge_with_callable_and_will_return::MergeWithCallableAndWillReturn),
        Box::new(mock_object_arg_create_stub_to_create_mock::MockObjectArgCreateStubToCreateMock),
        Box::new(mock_object_var_to_stub::MockObjectVarToStub),
        Box::new(named_argument_for_data_provider::NamedArgumentForDataProvider),
        Box::new(narrow_identical_with_consecutive::NarrowIdenticalWithConsecutive),
        Box::new(narrow_single_will_return_callback::NarrowSingleWillReturnCallback),
        Box::new(narrow_unused_set_up_defined_property::NarrowUnusedSetUpDefinedProperty),
        Box::new(no_setup_with_parent_call_override::NoSetupWithParentCallOverride),
        Box::new(parent_test_class_constructor::ParentTestClassConstructor),
        Box::new(prefer_phpunit_self_call::PreferPhpunitSelfCall),
        Box::new(prefer_phpunit_this_call::PreferPhpunitThisCall),
        Box::new(prefer_tests_with_camel_case::PreferTestsWithCamelCase),
        Box::new(prefer_tests_with_snake_case::PreferTestsWithSnakeCase),
        Box::new(property_create_mock_to_create_stub::PropertyCreateMockToCreateStub),
        Box::new(property_exists_without_assert::PropertyExistsWithoutAssert),
        Box::new(public_data_provider_class_method::PublicDataProviderClassMethod::with_providers(Arc::clone(&data.providers))),
        Box::new(remove_data_provider_test_prefix::RemoveDataProviderTestPrefix::with_registry(Arc::clone(&data.registry))),
        Box::new(remove_empty_test_method::RemoveEmptyTestMethod),
        Box::new(remove_expect_any_from_mock::RemoveExpectAnyFromMock),
        Box::new(remove_never_used_mock_property::RemoveNeverUsedMockProperty),
        Box::new(remove_override_final_construct_test_case::RemoveOverrideFinalConstructTestCase),
        Box::new(remove_set_methods_method_call::RemoveSetMethodsMethodCall),
        Box::new(remove_standalone_create_mock::RemoveStandaloneCreateMock),
        Box::new(replace_at_method_with_desired_matcher::ReplaceAtMethodWithDesiredMatcher),
        Box::new(replace_test_annotation_with_prefixed_function::ReplaceTestAnnotationWithPrefixedFunction),
        Box::new(requires_annotation_to_attribute::RequiresAnnotationToAttribute { php_version: None }),
        Box::new(scalar_argument_to_expected_param_type::ScalarArgumentToExpectedParamType::with_collector(Arc::clone(&data.signatures))),
        Box::new(scenario_to_test_annotation::ScenarioToTestAnnotation),
        Box::new(simpler_with_is_instance_of::SimplerWithIsInstanceOf),
        Box::new(simplify_foreach_instance_of::SimplifyForeachInstanceOf),
        Box::new(single_mock_property_type::SingleMockPropertyType),
        Box::new(single_with_consecutive_to_with::SingleWithConsecutiveToWith),
        Box::new(specific_assert_contains::SpecificAssertContains),
        Box::new(specific_assert_contains_without_identity::SpecificAssertContainsWithoutIdentity),
        Box::new(specific_assert_internal_type::SpecificAssertInternalType),
        Box::new(static_data_provider_class_method::StaticDataProviderClassMethod::with_providers(Arc::clone(&data.providers))),
        Box::new(string_cast_assert_string_contains_string::StringCastAssertStringContainsString),
        Box::new(test_listener_to_hooks::TestListenerToHooks),
        Box::new(test_with_annotation_to_attribute::TestWithAnnotationToAttribute::new(None)),
        Box::new(test_with_to_data_provider::TestWithToDataProvider),
        Box::new(ticket_annotation_to_attribute::TicketAnnotationToAttribute { php_version: None }),
        Box::new(type_will_return_callable_arrow_function::TypeWillReturnCallableArrowFunction::with_collector(Arc::clone(&data.signatures))),
        Box::new(use_specific_will_method::UseSpecificWillMethod),
        Box::new(use_specific_with_method::UseSpecificWithMethod),
        Box::new(void_method_with_callback_to_will_return_callback::VoidMethodWithCallbackToWillReturnCallback::with_collector(Arc::clone(&data.signatures))),
        Box::new(will_return_callback_fallback_to_return_false::WillReturnCallbackFallbackToReturnFalse),
        Box::new(with_callback_identical_to_standalone_asserts::WithCallbackIdenticalToStandaloneAsserts),
        Box::new(with_consecutive::WithConsecutive),
        Box::new(yield_data_provider::YieldDataProvider),
    ]
}

/// The void and scalar return type rules, PHP version unrestricted.
pub fn return_type_rules(data: &ProjectData) -> Vec<Box<dyn Rule>> {
    let registry = || Arc::clone(&data.registry);
    vec![
        Box::new(add_private_method_bool_return_type::AddPrivateMethodBoolReturnType::new()),
        Box::new(add_private_method_int_float_return_type::AddPrivateMethodIntFloatReturnType::new()),
        Box::new(add_private_method_string_return_type::AddPrivateMethodStringReturnType::new(None)),
        Box::new(add_private_method_void_return_type::AddPrivateMethodVoidReturnType::new(None)),
        Box::new(
            add_protected_method_void_return_type::AddProtectedMethodVoidReturnType::with_registry(None, registry()),
        ),
        Box::new(add_public_method_void_return_type::AddPublicMethodVoidReturnType::with_registry(None, registry())),
        Box::new(add_closure_void_return_type::AddClosureVoidReturnType::new(None)),
        Box::new(add_function_void_return_type::AddFunctionVoidReturnType::new(None)),
        Box::new(
            add_private_method_bool_return_type::AddPrivateMethodBoolReturnType::public_protected(
                None,
                Some(registry()),
            ),
        ),
        Box::new(
            add_private_method_int_float_return_type::AddPrivateMethodIntFloatReturnType::public_protected(
                None,
                Some(registry()),
            ),
        ),
        Box::new(add_private_method_string_return_type::AddPrivateMethodStringReturnType::new_public_protected(None)),
        Box::new(
            add_method_native_bool_call_return_type::AddMethodNativeBoolCallReturnType::with_registry(
                None,
                Some(registry()),
            ),
        ),
        Box::new(
            add_method_strict_string_return_type::AddMethodStrictStringReturnType::with_registry(None, registry()),
        ),
        Box::new(
            add_method_strict_numeric_return_type::AddMethodStrictNumericReturnType::with_registry(
                None,
                Some(registry()),
            ),
        ),
    ]
}

/// The rules of the dead-code set, PHP version unrestricted.
pub fn dead_code_rules(data: &ProjectData) -> Vec<Box<dyn Rule>> {
    let registry = || Arc::clone(&data.registry);
    let signatures = || Arc::clone(&data.signatures);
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
        Box::new(remove_empty_class_method::RemoveEmptyClassMethod::with_collectors(
            signatures(),
            Arc::clone(&data.method_call_names),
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
        Box::new(
            remove_unused_public_method_param::RemoveUnusedPublicMethodParam::with_collector(Arc::clone(
                &data.method_call_arguments,
            )),
        ),
        Box::new(remove_unused_promoted_property::RemoveUnusedPromotedProperty),
        Box::new(remove_unused_variable_assign::RemoveUnusedVariableAssign),
        Box::new(remove_unused_closure_use::RemoveUnusedClosureUse),
        Box::new(remove_duplicated_array_key::RemoveDuplicatedArrayKey::new()),
        Box::new(simplify_if_else_with_same_content::SimplifyIfElseWithSameContent),
        Box::new(remove_null_property_initialization::RemoveNullPropertyInitialization::new()),
        Box::new(remove_dead_statement::RemoveDeadStatement::new()),
        Box::new(remove_dead_try_catch::RemoveDeadTryCatch::new()),
        Box::new(remove_and_true::RemoveAndTrue::new()),
        Box::new(direct_return::DirectReturn::new()),
        Box::new(remove_unreachable_statement::RemoveUnreachableStatement),
        Box::new(remove_dead_continue::RemoveDeadContinue),
        Box::new(remove_duplicated_case_in_switch::RemoveDuplicatedCaseInSwitch),
        Box::new(remove_double_assign::RemoveDoubleAssign::new()),
        Box::new(remove_null_arg_on_null_default_param::RemoveNullArgOnNullDefaultParam::with_collector(signatures())),
        Box::new(remove_parent_call_without_parent::RemoveParentCallWithoutParent::new()),
        Box::new(remove_unused_constructor_param::RemoveUnusedConstructorParam),
        Box::new(remove_unused_non_empty_array_before_foreach::RemoveUnusedNonEmptyArrayBeforeForeach),
        Box::new(remove_dead_condition_above_return::RemoveDeadConditionAboveReturn::new()),
        Box::new(remove_next_same_value_condition::RemoveNextSameValueCondition::new()),
        Box::new(remove_overridden_assign_before_if_else::RemoveOverriddenAssignBeforeIfElse::new()),
        Box::new(remove_concat_autocast::RemoveConcatAutocast::new()),
        Box::new(remove_useless_ternary::RemoveUselessTernary),
        Box::new(ternary_to_boolean_and::TernaryToBooleanAnd),
        Box::new(remove_dead_zero_and_one_operation::RemoveDeadZeroAndOneOperation::new()),
        Box::new(replace_block_to_its_stmts::ReplaceBlockToItsStmts),
        Box::new(remove_php_version_check::RemovePhpVersionCheck::with_version(None)),
        Box::new(remove_condition_exact_return::RemoveConditionExactReturn::new()),
        Box::new(remove_recasting::RemoveRecasting::with_collector(None, signatures())),
        Box::new(reduce_always_false_if_or::ReduceAlwaysFalseIfOr),
        Box::new(remove_always_true_if_condition::RemoveAlwaysTrueIfCondition),
        Box::new(remove_double_self_assign::RemoveDoubleSelfAssign),
        Box::new(remove_dead_instance_of::RemoveDeadInstanceOf::with_registry(registry())),
        Box::new(remove_typed_property_dead_instance_of::RemoveTypedPropertyDeadInstanceOf::with_registry(registry())),
        Box::new(
            remove_default_value_from_assigned_property::RemoveDefaultValueFromAssignedProperty::with_registry(
                registry(),
            ),
        ),
        Box::new(remove_useless_assign_from_property_promotion::RemoveUselessAssignFromPropertyPromotion),
        Box::new(
            remove_argument_from_default_parent_call::RemoveArgumentFromDefaultParentCall::with_collector(signatures()),
        ),
        Box::new(
            remove_parent_delegating_class_method::RemoveParentDelegatingClassMethod::with_collector(signatures()),
        ),
        Box::new(remove_dead_catch::RemoveDeadCatch::with_collector(signatures())),
        Box::new(
            remove_null_arg_on_null_default_param::RemoveNullArgOnNullDefaultParam::named_with_collector(signatures()),
        ),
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

/// The Doctrine rules, PHP version unrestricted.
pub fn doctrine_rules(data: &ProjectData) -> Vec<Box<dyn Rule>> {
    let registry = || Arc::clone(&data.registry);
    let columns = || Arc::clone(&data.doctrine_columns);
    vec![
        Box::new(doctrine::add_annotation_to_repository::AddAnnotationToRepository),
        Box::new(doctrine::add_dependent_fixture_interface::AddDependentFixtureInterface::with_registry(registry())),
        Box::new(doctrine::add_get_reference_type::AddGetReferenceType::with_collector(
            Some(registry()),
            Some(Arc::clone(&data.signatures)),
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
        Box::new(doctrine::event_subscriber_interface_to_attribute::EventSubscriberInterfaceToAttribute::new(None)),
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
        Box::new(doctrine::replace_lifecycle_event_args::ReplaceLifecycleEventArgs::with_collector(Some(registry()), Some(Arc::clone(&data.signatures)))),
        Box::new(doctrine::return_array_to_new_array_collection::ReturnArrayToNewArrayCollection),
        Box::new(doctrine::return_collection_docblock::ReturnCollectionDocblock),
        Box::new(doctrine::set_array_to_new_collection::SetArrayToNewCollection::with_registry(Some(registry()), Some(Arc::clone(&data.signatures)))),
        Box::new(doctrine::set_parameters_array_to_collection::SetParametersArrayToCollection::with_registry(registry())),
        Box::new(doctrine::split_delete_update_alias_arg::SplitDeleteUpdateAliasArg::with_registry(registry())),
        Box::new(doctrine::statement_execute_to_execute_query_or_execute_statement::StatementExecuteToExecuteQueryOrExecuteStatement::with_registry(registry())),
        Box::new(doctrine::transactional_to_wrap_in_transaction::TransactionalToWrapInTransaction::with_registry(registry())),
        Box::new(doctrine::typed_expression_to_expression_with_return_type::TypedExpressionToExpressionWithReturnType),
        Box::new(doctrine::typed_property_from_column_type::TypedPropertyFromColumnType::with_registry(None, Some(registry()))),
        Box::new(doctrine::typed_property_from_to_many_relation_type::TypedPropertyFromToManyRelationType::with_version(None)),
        Box::new(doctrine::typed_property_from_to_one_relation_type::TypedPropertyFromToOneRelationType::with_registry(None, Some(registry()))),
        Box::new(doctrine::use_result_cache_to_enable_result_cache::UseResultCacheToEnableResultCache::with_registry(registry())),
    ]
}

/// The Pest upgrade rules.
pub fn pest_rules(data: &ProjectData) -> Vec<Box<dyn Rule>> {
    vec![
        Box::new(pest_tap_to_defer::PestTapToDefer),
        Box::new(
            pest_expect_object_to_have_method_to_class::PestExpectObjectToHaveMethodToClass::with_registry(Arc::clone(
                &data.registry,
            )),
        ),
        Box::new(pest_theme_to_printer::PestThemeToPrinter),
        Box::new(pest_uses_compact_to_printer_compact::PestUsesCompactToPrinterCompact),
        Box::new(pest_remove_covers_nothing::PestRemoveCoversNothing),
    ]
}

/// The Symfony rules, PHP version unrestricted, package-gated rules off.
pub fn symfony_rules(data: &ProjectData) -> Vec<Box<dyn Rule>> {
    let registry = || Arc::clone(&data.registry);
    let signatures = || Arc::clone(&data.signatures);
    vec![
        Box::new(symfony::add_admin_recipients_provider_interface::AddAdminRecipientsProviderInterface::with_registry(registry())),
        Box::new(symfony::add_default_protocol_to_url_type::AddDefaultProtocolToUrlType::with_registry(registry())),
        Box::new(symfony::add_format_argument_to_ulid_is_valid::AddFormatArgumentToUlidIsValid),
        Box::new(symfony::add_get_supported_types_to_normalizer::AddGetSupportedTypesToNormalizer::with_registry(registry(), signatures())),
        // reco enables it only for a project proven on symfony/validator 7.1 up to 8.0, rustor reads no composer data
        Box::new(symfony::add_require_tld_to_url_constraint::AddRequireTldToUrlConstraint::for_validator(false)),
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
        Box::new(symfony::console_execute_return_int::ConsoleExecuteReturnInt::with_registry(registry())),
        Box::new(symfony::constraint_options_to_named_arguments::ConstraintOptionsToNamedArguments),
        Box::new(symfony::constraint_url_option::ConstraintUrlOption::with_registry(registry())),
        Box::new(symfony::constraint_validator_validate_to_validate_in_context::ConstraintValidatorValidateToValidateInContext::with_registry(registry())),
        Box::new(symfony::container_builder_compile_env_argument::ContainerBuilderCompileEnvArgument::with_registry(registry())),
        // rustor reads no container dump yet, so the rule has no service map and changes nothing
        Box::new(symfony::container_get_name_to_type_in_tests::ContainerGetNameToTypeInTests::new(Some(registry()), None)),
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
        Box::new(symfony::make_dispatch_first_argument_event::MakeDispatchFirstArgumentEvent::with_registry(registry())),
        Box::new(symfony::option_name::OptionName::with_registry(registry())),
        Box::new(symfony::parse_file::ParseFile),
        Box::new(symfony::root_node_tree_builder::RootNodeTreeBuilder::with_registry(registry())),
        Box::new(symfony::string_cast_debug_response::StringCastDebugResponse::with_registry(registry())),
        // rustor reads no container dump yet, so only the core form type names are known
        Box::new(symfony::string_form_type_to_class::StringFormTypeToClass::with_registry(Some(registry()), None)),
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
        Box::new(symfony::request_query_to_map_query_parameter::RequestQueryToMapQueryParameter::with_registry(None, registry())),
        Box::new(symfony::response_create_to_new::ResponseCreateToNew),
        Box::new(symfony::response_return_type_controller_action::ResponseReturnTypeControllerAction::with_registry(None, registry(), signatures())),
        Box::new(symfony::response_status_code::ResponseStatusCode::with_registry(registry(), signatures())),
        Box::new(symfony::route_attribute_getter_to_property::RouteAttributeGetterToProperty::with_registry(registry())),
        Box::new(symfony::route_collection_builder_to_routing_configurator::RouteCollectionBuilderToRoutingConfigurator::with_registry(registry())),
        Box::new(symfony::route_loader_interface_to_attribute::RouteLoaderInterfaceToAttribute),
        Box::new(symfony::route_requirement_string_to_constant::RouteRequirementStringToConstant),
        Box::new(symfony::schedule_with_to_add::ScheduleWithToAdd::with_registry(registry())),
        Box::new(symfony::security_attribute_to_is_granted_attribute::SecurityAttributeToIsGrantedAttribute),
        Box::new(symfony::serializer_attribute_getter_to_property::SerializerAttributeGetterToProperty::with_registry(registry())),
        Box::new(symfony::service_args_to_service_named_arg::ServiceArgsToServiceNamedArg::with_collector(signatures())),
        // rustor reads no container dump yet, so the rule has no service map and changes nothing
        Box::new(symfony::service_set_string_name_to_class_name::ServiceSetStringNameToClassName::new(None)),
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
        Box::new(symfony::load_validator_metadata_to_attribute::LoadValidatorMetadataToAttribute::with_collector(None, Some(signatures()))),
        Box::new(symfony::logout_handler_to_logout_event_subscriber::LogoutHandlerToLogoutEventSubscriber::new()),
        Box::new(symfony::logout_success_handler_to_logout_event_subscriber::LogoutSuccessHandlerToLogoutEventSubscriber::new()),
        Box::new(symfony::magic_closure_twig_extension_to_native_methods::MagicClosureTwigExtensionToNativeMethods::with_registry(None, registry())),
        Box::new(symfony::masterminds_parser_to_native_parser::MastermindsParserToNativeParser::with_version(None)),
        Box::new(symfony::max_length_symfony_form_option_to_attr::MaxLengthSymfonyFormOptionToAttr::with_registry(registry())),
        Box::new(symfony::merge_method_annotation_to_route_annotation::MergeMethodAnnotationToRouteAnnotation),
        Box::new(symfony::merge_service_name_type::MergeServiceNameType),
        // rustor reads no container dump yet, so only the interface path applies, not container-tagged handlers
        Box::new(symfony::message_handler_interface_to_attribute::MessageHandlerInterfaceToAttribute::with_registry(Some(registry()), None)),
        Box::new(symfony::message_subscriber_interface_to_attribute::MessageSubscriberInterfaceToAttribute::new()),
        Box::new(symfony::email_mode_to_constant::EmailModeToConstant),
        Box::new(symfony::empty_base_path_to_root::EmptyBasePathToRoot),
        Box::new(symfony::enable_validation_attributes::EnableValidationAttributes),
        Box::new(symfony::error_names_property_to_constant::ErrorNamesPropertyToConstant::with_registry(registry())),
        // rustor reads no container dump yet, so the rule has no service map and changes nothing
        Box::new(symfony::event_listener_to_event_subscriber::EventListenerToEventSubscriber::new(None, Some(registry()), None)),
        Box::new(symfony::event_subscriber_method_return_void::EventSubscriberMethodReturnVoid::with_registry(registry(), signatures())),
        // reco converts only for a project proven to require symfony/framework-bundle, rustor reads no composer data
        Box::new(symfony::event_subscriber_to_attribute::EventSubscriberToAttribute::with_registry(false, registry())),
        Box::new(symfony::form_builder_set_data_mapper::FormBuilderSetDataMapper::with_registry(registry())),
        Box::new(symfony::form_type_get_parent::FormTypeGetParent::with_registry(registry())),
        Box::new(symfony::form_type_instance_to_class_const::FormTypeInstanceToClassConst::with_registry(registry())),
        Box::new(symfony::from_service_public_to_defaults_public::FromServicePublicToDefaultsPublic),
        Box::new(symfony::get_by_symfony_string_to_constructor_injection::GetBySymfonyStringToConstructorInjection::with_version(registry(), None)),
        Box::new(symfony::get_filters_and_functions_to_as_twig_attribute::GetFiltersAndFunctionsToAsTwigAttribute::with_registry(registry())),
        Box::new(symfony::get_helper_controller_to_service::GetHelperControllerToService::with_version(None)),
        Box::new(symfony::get_nested_exceptions_to_get_wrapped_exceptions::GetNestedExceptionsToGetWrappedExceptions::with_registry(registry())),
        // rustor reads no container dump yet, so only `SomeService::class` lookups resolve
        Box::new(symfony::get_to_constructor_injection::GetToConstructorInjection::new(None, Some(registry()), None)),
        Box::new(symfony::narrow_event_dispatcher_autowiring_type::NarrowEventDispatcherAutowiringType),
        Box::new(symfony::narrow_json_streamer_autowiring_type::NarrowJsonStreamerAutowiringType),
        Box::new(symfony::narrow_rate_limiter_factory_autowiring_type::NarrowRateLimiterFactoryAutowiringType),
        Box::new(symfony::nested_options_set_default_to_set_options::NestedOptionsSetDefaultToSetOptions::with_registry(registry())),
        Box::new(symfony::param_and_env_attribute::ParamAndEnvAttribute),
        Box::new(symfony::param_converter_attribute_to_map_entity_attribute::ParamConverterAttributeToMapEntityAttribute),
        Box::new(symfony::param_type_from_route_required_regex::ParamTypeFromRouteRequiredRegex::with_registry(registry())),
        Box::new(symfony::parameter_bag_typed_get_method_call::ParameterBagTypedGetMethodCall::with_registry(registry())),
        Box::new(symfony::previous_admin_role_to_is_impersonator::PreviousAdminRoleToIsImpersonator),
        Box::new(symfony::property_accessor_creation_boolean_to_flags::PropertyAccessorCreationBooleanToFlags),
        Box::new(symfony::property_path_mapper_to_data_mapper::PropertyPathMapperToDataMapper),
        Box::new(symfony::push_request_to_request_stack_constructor::PushRequestToRequestStackConstructor),
        Box::new(symfony::read_only_option_to_attribute::ReadOnlyOptionToAttribute::with_registry(registry())),
        Box::new(symfony::redirect_to_route::RedirectToRoute::with_registry(registry())),
        Box::new(symfony::redispatch_message_to_transport_names_stamp::RedispatchMessageToTransportNamesStamp::with_registry(registry())),
        Box::new(symfony::reflection_extractor_enable_magic_call_extractor::ReflectionExtractorEnableMagicCallExtractor::with_registry(registry())),
        Box::new(symfony::remove_annotated_classes_to_compile::RemoveAnnotatedClassesToCompile::with_registry(registry())),
        Box::new(symfony::remove_browser_use_html5_parser_call::RemoveBrowserUseHtml5ParserCall::with_collector(None, registry(), signatures())),
        Box::new(symfony::remove_constructor_autowire_service::RemoveConstructorAutowireService::with_collector(signatures())),
        Box::new(symfony::remove_crawler_use_html5_parser_argument::RemoveCrawlerUseHtml5ParserArgument::with_version(None)),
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

/// The downgrade rules, which rewrite newer PHP for an older version. `downgrade-attribute-to-annotation` is left
/// out, as it does nothing without configuration.
pub fn downgrade_rules(data: &ProjectData) -> Vec<Box<dyn Rule>> {
    let registry = || Arc::clone(&data.registry);
    let signatures = || Arc::clone(&data.signatures);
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
        Box::new(downgrade::downgrade_clamp::DowngradeClamp),
        Box::new(downgrade::downgrade_deprecated_attribute::DowngradeDeprecatedAttribute),
        Box::new(downgrade::downgrade_dynamic_class_const_fetch::DowngradeDynamicClassConstFetch),
        Box::new(downgrade::downgrade_exit_named_argument::DowngradeExitNamedArgument),
        Box::new(
            downgrade::downgrade_enum_to_constant_list_class::DowngradeEnumToConstantListClass::with_enums(Arc::clone(
                &data.enums,
            )),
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
            downgrade::downgrade_iterator_count_to_array::DowngradeIteratorCountToArray::with_registry(registry()),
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
    let registry = || Arc::clone(&data.registry);
    vec![
        Box::new(remove_redundant_tags::RemoveRedundantTags::with_registry(registry())),
        Box::new(remove_useless_var_tag::RemoveUselessVarTag::with_registry(registry())),
        Box::new(remove_redundant_tags::RemoveRedundantTags::with_registry(registry()).param_only()),
        Box::new(remove_redundant_tags::RemoveRedundantTags::with_registry(registry()).return_only()),
    ]
}
