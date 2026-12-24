//! Adds a `bool` return type to a method or function when every return yields a call to a
//! native function that always returns bool, another expression that is bool
//! by its syntax or a true/false literal, with at least one return that is not
//! a literal. A `@return bool` tag the native type now restates is removed.
//! Requires PHP 7.0+.
//!
//! A public or protected method is held back when a subclass overrides it or
//! its hierarchy cannot be proven.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClassMethod, StmtFunction, StmtReturn};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::boolexpr;
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::methodreturn;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};

const CONST_AND_STRICT_RECTOR: &str = "BoolReturnTypeFromBooleanConstAndStrictReturnsRector";
const STRICT_RECTOR: &str = "BoolReturnTypeFromBooleanStrictReturnsRector";

/// Types methods returning native bool calls.
#[derive(Default)]
pub struct AddMethodNativeBoolCallReturnType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
    /// Whether a true/false literal must be among the returns, or must not be, when only one of the Rector
    /// rules is picked.
    literal_return: Option<bool>,
}

impl AddMethodNativeBoolCallReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddMethodNativeBoolCallReturnType {
            php_version,
            ..Default::default()
        }
    }

    /// Resolves subclasses against project-wide data, so an override declared
    /// in another file blocks the change.
    pub fn with_registry(php_version: Option<Version>, class_registry: Option<Arc<Registry>>) -> Self {
        AddMethodNativeBoolCallReturnType {
            php_version,
            class_registry,
            literal_return: None,
        }
    }
}

impl Rule for AddMethodNativeBoolCallReturnType {
    fn name(&self) -> &'static str {
        "add-method-native-bool-call-return-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let built;
        let class_registry = match &self.class_registry {
            Some(class_registry) => class_registry.as_ref(),
            None => {
                built = methodreturn::file_registry(root);
                &built
            }
        };
        let untyped_methods = collect_untyped_methods(root);
        let mut changed = false;
        methodreturn::type_overridable_methods(context.arena, root, class_registry, &mut |returns, _| {
            let type_name = self.are_typed_returns(returns).then(|| "bool".to_string());
            changed |= type_name.is_some();
            type_name
        });
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && method.return_type.is_some()
                && untyped_methods.contains(&std::ptr::from_ref(&**method))
            {
                remove_return_bool_tag(context.arena, method);
            }
            if let Node::StmtFunction(function) = node
                && function.return_type.is_none()
                && self.is_bool_function(function)
            {
                function.return_type = Some(methodreturn::type_identifier(context.arena, "bool"));
                changed = true;
            }
            true
        });
        changed
    }

    fn only_rector_rules(&mut self, rector_rules: &[String]) {
        let with_literal = rector_rules.iter().any(|rule| rule == CONST_AND_STRICT_RECTOR);
        let without_literal = rector_rules.iter().any(|rule| rule == STRICT_RECTOR);
        self.literal_return = (with_literal != without_literal).then_some(with_literal);
    }
}

impl AddMethodNativeBoolCallReturnType {
    /// Whether the function never falls off the end and its returns are typed, as for a method.
    fn is_bool_function(&self, function: &StmtFunction<'_>) -> bool {
        let Some(statements) = function.stmts.as_deref() else {
            return false;
        };
        if !statements.last().is_some_and(methodreturn::always_returns) {
            return false;
        }
        let returns: Vec<_> = statements.iter().flat_map(methodreturn::collect_returns).collect();
        self.are_typed_returns(&returns)
    }

    /// Whether the returns are bool, with or without a literal as the picked Rector rule asks.
    fn are_typed_returns(&self, returns: &[&StmtReturn<'_>]) -> bool {
        are_bool_returns(returns)
            && self.literal_return.is_none_or(|literal_return| {
                returns.iter().any(|return_node| is_literal(return_node)) == literal_return
            })
    }
}

/// Every method without a return type, so the ones this rule types can be
/// found afterwards.
fn collect_untyped_methods<'a>(root: &Node<'a>) -> HashSet<*const StmtClassMethod<'a>> {
    let mut methods = HashSet::new();
    inspect(root, &mut |node| {
        if let Node::StmtClassMethod(method) = node
            && method.return_type.is_none()
        {
            methods.insert(std::ptr::from_ref(&**method));
        }
        true
    });
    methods
}

/// Drops a `@return bool` tag the native type now restates. A tag carrying a
/// description is kept, so no prose is lost.
fn remove_return_bool_tag<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>) {
    let Some(carrier) = docblock::leading_token_mut(method) else {
        return;
    };
    let Some((doc_index, comment)) = docblock::doc_comment(Some(carrier)) else {
        return;
    };
    let mut kept = Vec::new();
    let mut removed = false;
    for line in comment.split('\n') {
        if !removed
            && let Some(return_tag) = docblock::parse_return_line(line)
            && return_tag.description.is_empty()
            && is_bool_type(&return_tag.r#type)
        {
            removed = true;
            continue;
        }
        kept.push(line);
    }
    if removed {
        docblock::update(arena, carrier, doc_index, &docblock::tidy(&kept.join("\n")));
    }
}

fn is_bool_type(type_text: &str) -> bool {
    type_text.eq_ignore_ascii_case("bool") || type_text.eq_ignore_ascii_case("boolean")
}

/// Requires every return to be bool and at least one not to be a literal;
/// literal-only methods are left to add-private-method-bool-return-type.
fn are_bool_returns(returns: &[&StmtReturn<'_>]) -> bool {
    let is_bool = |return_node: &&StmtReturn<'_>| return_node.expr.as_ref().and_then(classify_bool_return).is_some();
    !returns.is_empty() && returns.iter().all(is_bool) && !returns.iter().all(|return_node| is_literal(return_node))
}

fn is_literal(return_node: &StmtReturn<'_>) -> bool {
    return_node
        .expr
        .as_ref()
        .is_some_and(|expr| boolexpr::is_true(expr) || boolexpr::is_false(expr))
}

/// Maps a native bool function call, a syntactically bool expression or a
/// true/false literal to `bool`.
fn classify_bool_return(expr: &Node<'_>) -> Option<&'static str> {
    let is_bool = match expr {
        Node::ExprFunctionCall(_) => is_bool_function_call(expr),
        _ => boolexpr::is_bool(expr),
    };
    is_bool.then_some("bool")
}

/// Whether expr calls a native function that always returns bool.
pub fn is_bool_function_call(expr: &Node<'_>) -> bool {
    let Node::ExprFunctionCall(call) = expr else {
        return false;
    };
    // a namespaced name is some other function
    let Some(part) = single_name_part(call.function.as_ref()) else {
        return false;
    };
    if BOOL_FUNCTIONS
        .binary_search(&text(part.value).to_lowercase().as_str())
        .is_err()
    {
        return false;
    }
    // `in_array(...)` is a first-class callable, yielding a Closure rather than a call result
    !call.args.iter().flatten().any(|argument| {
        matches!(argument, Node::Argument(argument) if argument.variadic_tkn.is_some() && argument.expr.is_none())
    })
}

/// The native functions, lowercased and sorted, whose return type is bool (or
/// its true/false subtypes) on every PHP version from 7.0 on. Generated from
/// JetBrains phpstorm-stubs, restricted to extensions bundled with php-src.
const BOOL_FUNCTIONS: &[&str] = &[
    "array_all",
    "array_any",
    "array_is_list",
    "array_key_exists",
    "array_multisort",
    "array_walk",
    "array_walk_recursive",
    "arsort",
    "asort",
    "assert",
    "boolval",
    "bzclose",
    "bzflush",
    "chdir",
    "checkdate",
    "checkdnsrr",
    "chgrp",
    "chmod",
    "chown",
    "chroot",
    "class_alias",
    "class_exists",
    "cli_set_process_title",
    "closelog",
    "collator_asort",
    "collator_set_attribute",
    "collator_sort",
    "collator_sort_with_sort_keys",
    "copy",
    "ctype_alnum",
    "ctype_alpha",
    "ctype_cntrl",
    "ctype_digit",
    "ctype_graph",
    "ctype_lower",
    "ctype_print",
    "ctype_punct",
    "ctype_space",
    "ctype_upper",
    "ctype_xdigit",
    "curl_multi_setopt",
    "curl_setopt",
    "curl_setopt_array",
    "curl_share_setopt",
    "curl_upkeep",
    "date_default_timezone_set",
    "datefmt_is_lenient",
    "datefmt_set_calendar",
    "datefmt_set_pattern",
    "dba_delete",
    "dba_exists",
    "dba_insert",
    "dba_optimize",
    "dba_replace",
    "dba_sync",
    "define",
    "defined",
    "dl",
    "dns_check_record",
    "dns_get_mx",
    "enchant_broker_dict_exists",
    "enchant_broker_free",
    "enchant_broker_free_dict",
    "enchant_broker_set_dict_path",
    "enchant_broker_set_ordering",
    "enchant_dict_check",
    "enchant_dict_is_added",
    "enchant_dict_is_in_session",
    "enchant_dict_quick_check",
    "enum_exists",
    "error_log",
    "extension_loaded",
    "fclose",
    "fdatasync",
    "feof",
    "fflush",
    "file_exists",
    "filter_has_var",
    "finfo_close",
    "finfo_set_flags",
    "flock",
    "fnmatch",
    "fsync",
    "ftp_alloc",
    "ftp_append",
    "ftp_cdup",
    "ftp_chdir",
    "ftp_close",
    "ftp_delete",
    "ftp_exec",
    "ftp_fget",
    "ftp_fput",
    "ftp_get",
    "ftp_login",
    "ftp_pasv",
    "ftp_put",
    "ftp_quit",
    "ftp_rename",
    "ftp_rmdir",
    "ftp_set_option",
    "ftp_site",
    "ftruncate",
    "function_exists",
    "gc_enabled",
    "getmxrr",
    "gmp_perfect_power",
    "gmp_perfect_square",
    "gmp_testbit",
    "gzclose",
    "gzeof",
    "gzrewind",
    "hash_equals",
    "hash_update",
    "hash_update_file",
    "header_register_callback",
    "headers_sent",
    "iconv_set_encoding",
    "imagealphablending",
    "imageantialias",
    "imagearc",
    "imageavif",
    "imagebmp",
    "imagechar",
    "imagecharup",
    "imagecolordeallocate",
    "imagecolormatch",
    "imageconvolution",
    "imagecopy",
    "imagecopymerge",
    "imagecopymergegray",
    "imagecopyresampled",
    "imagecopyresized",
    "imagedashedline",
    "imagedestroy",
    "imageellipse",
    "imagefill",
    "imagefilledarc",
    "imagefilledellipse",
    "imagefilledpolygon",
    "imagefilledrectangle",
    "imagefilltoborder",
    "imagefilter",
    "imageflip",
    "imagegammacorrect",
    "imagegd",
    "imagegd2",
    "imagegif",
    "imageinterlace",
    "imageistruecolor",
    "imagejpeg",
    "imagelayereffect",
    "imageline",
    "imageopenpolygon",
    "imagepalettetotruecolor",
    "imagepng",
    "imagepolygon",
    "imagerectangle",
    "imagesavealpha",
    "imagesetbrush",
    "imagesetclip",
    "imagesetinterpolation",
    "imagesetpixel",
    "imagesetstyle",
    "imagesetthickness",
    "imagesettile",
    "imagestring",
    "imagestringup",
    "imagetruecolortopalette",
    "imagewbmp",
    "imagewebp",
    "imagexbm",
    "import_request_variables",
    "in_array",
    "interface_exists",
    "intl_is_failure",
    "intlcal_add",
    "intlcal_after",
    "intlcal_before",
    "intlcal_equals",
    "intlcal_in_daylight_time",
    "intlcal_is_equivalent_to",
    "intlcal_is_lenient",
    "intlcal_is_set",
    "intlcal_is_weekend",
    "intlcal_roll",
    "intlcal_set_time",
    "intlcal_set_time_zone",
    "intlgregcal_is_leap_year",
    "intlgregcal_set_gregorian_change",
    "intltz_get_offset",
    "intltz_has_same_rules",
    "intltz_use_daylight_time",
    "is_a",
    "is_array",
    "is_bool",
    "is_callable",
    "is_countable",
    "is_dir",
    "is_double",
    "is_executable",
    "is_file",
    "is_finite",
    "is_float",
    "is_infinite",
    "is_int",
    "is_integer",
    "is_iterable",
    "is_link",
    "is_long",
    "is_nan",
    "is_null",
    "is_numeric",
    "is_object",
    "is_readable",
    "is_real",
    "is_resource",
    "is_scalar",
    "is_soap_fault",
    "is_string",
    "is_subclass_of",
    "is_uploaded_file",
    "is_writable",
    "is_writeable",
    "json_validate",
    "key_exists",
    "krsort",
    "ksort",
    "lchgrp",
    "lchown",
    "ldap_add",
    "ldap_bind",
    "ldap_close",
    "ldap_control_paged_result",
    "ldap_control_paged_result_response",
    "ldap_delete",
    "ldap_get_option",
    "ldap_mod_add",
    "ldap_mod_del",
    "ldap_mod_replace",
    "ldap_modify",
    "ldap_modify_batch",
    "ldap_parse_exop",
    "ldap_parse_reference",
    "ldap_parse_result",
    "ldap_rename",
    "ldap_sasl_bind",
    "ldap_set_option",
    "ldap_set_rebind_proc",
    "ldap_sort",
    "ldap_start_tls",
    "ldap_unbind",
    "libxml_disable_entity_loader",
    "libxml_set_external_entity_loader",
    "libxml_use_internal_errors",
    "link",
    "locale_is_right_to_left",
    "mail",
    "mb_check_encoding",
    "mb_ereg",
    "mb_ereg_match",
    "mb_ereg_search",
    "mb_ereg_search_init",
    "mb_ereg_search_setpos",
    "mb_parse_str",
    "mb_send_mail",
    "method_exists",
    "mkdir",
    "move_uploaded_file",
    "msg_queue_exists",
    "msg_receive",
    "msg_remove_queue",
    "msg_send",
    "msg_set_queue",
    "msgfmt_set_pattern",
    "mysqli_autocommit",
    "mysqli_begin_transaction",
    "mysqli_change_user",
    "mysqli_close",
    "mysqli_commit",
    "mysqli_data_seek",
    "mysqli_debug",
    "mysqli_dump_debug_info",
    "mysqli_execute",
    "mysqli_fetch",
    "mysqli_field_seek",
    "mysqli_kill",
    "mysqli_more_results",
    "mysqli_multi_query",
    "mysqli_next_result",
    "mysqli_options",
    "mysqli_ping",
    "mysqli_real_connect",
    "mysqli_real_query",
    "mysqli_refresh",
    "mysqli_release_savepoint",
    "mysqli_report",
    "mysqli_rollback",
    "mysqli_savepoint",
    "mysqli_select_db",
    "mysqli_send_long_data",
    "mysqli_set_charset",
    "mysqli_set_local_infile_handler",
    "mysqli_set_opt",
    "mysqli_ssl_set",
    "mysqli_stmt_attr_set",
    "mysqli_stmt_bind_param",
    "mysqli_stmt_bind_result",
    "mysqli_stmt_close",
    "mysqli_stmt_execute",
    "mysqli_stmt_more_results",
    "mysqli_stmt_next_result",
    "mysqli_stmt_prepare",
    "mysqli_stmt_reset",
    "mysqli_stmt_send_long_data",
    "mysqli_stmt_store_result",
    "mysqli_thread_safe",
    "natcasesort",
    "natsort",
    "normalizer_is_normalized",
    "numfmt_set_attribute",
    "numfmt_set_pattern",
    "numfmt_set_symbol",
    "numfmt_set_text_attribute",
    "ob_clean",
    "ob_end_clean",
    "ob_end_flush",
    "ob_flush",
    "ob_start",
    "odbc_binmode",
    "odbc_commit",
    "odbc_connection_string_is_quoted",
    "odbc_connection_string_should_quote",
    "odbc_execute",
    "odbc_fetch_row",
    "odbc_free_result",
    "odbc_longreadlen",
    "odbc_next_result",
    "odbc_rollback",
    "odbc_setoption",
    "opcache_compile_file",
    "opcache_invalidate",
    "opcache_is_script_cached",
    "opcache_is_script_cached_in_file_cache",
    "opcache_reset",
    "openlog",
    "openssl_cms_decrypt",
    "openssl_cms_encrypt",
    "openssl_cms_read",
    "openssl_cms_sign",
    "openssl_cms_verify",
    "openssl_csr_export",
    "openssl_csr_export_to_file",
    "openssl_open",
    "openssl_pkcs12_export",
    "openssl_pkcs12_export_to_file",
    "openssl_pkcs12_read",
    "openssl_pkcs7_decrypt",
    "openssl_pkcs7_encrypt",
    "openssl_pkcs7_read",
    "openssl_pkcs7_sign",
    "openssl_pkey_export",
    "openssl_pkey_export_to_file",
    "openssl_private_decrypt",
    "openssl_private_encrypt",
    "openssl_public_decrypt",
    "openssl_public_encrypt",
    "openssl_sign",
    "openssl_spki_verify",
    "openssl_x509_check_private_key",
    "openssl_x509_export",
    "openssl_x509_export_to_file",
    "output_add_rewrite_var",
    "output_reset_rewrite_vars",
    "password_needs_rehash",
    "password_verify",
    "pcntl_async_signals",
    "pcntl_exec",
    "pcntl_setcpuaffinity",
    "pcntl_setpriority",
    "pcntl_signal",
    "pcntl_signal_dispatch",
    "pcntl_sigprocmask",
    "pcntl_unshare",
    "pcntl_waitid",
    "pcntl_wifcontinued",
    "pcntl_wifexited",
    "pcntl_wifsignaled",
    "pcntl_wifstopped",
    "pg_cancel_query",
    "pg_change_password",
    "pg_close",
    "pg_connection_busy",
    "pg_connection_reset",
    "pg_consume_input",
    "pg_copy_from",
    "pg_end_copy",
    "pg_free_result",
    "pg_freeresult",
    "pg_lo_close",
    "pg_lo_export",
    "pg_lo_seek",
    "pg_lo_truncate",
    "pg_lo_unlink",
    "pg_loclose",
    "pg_loexport",
    "pg_lounlink",
    "pg_ping",
    "pg_put_line",
    "pg_result_seek",
    "pg_set_chunked_rows_size",
    "pg_trace",
    "pg_untrace",
    "phpcredits",
    "phpinfo",
    "posix_access",
    "posix_eaccess",
    "posix_initgroups",
    "posix_isatty",
    "posix_kill",
    "posix_mkfifo",
    "posix_mknod",
    "posix_setegid",
    "posix_seteuid",
    "posix_setgid",
    "posix_setpgid",
    "posix_setrlimit",
    "posix_setuid",
    "proc_nice",
    "proc_terminate",
    "property_exists",
    "putenv",
    "readline_add_history",
    "readline_callback_handler_install",
    "readline_callback_handler_remove",
    "readline_clear_history",
    "readline_completion_function",
    "readline_read_history",
    "readline_write_history",
    "register_tick_function",
    "rename",
    "restore_error_handler",
    "restore_exception_handler",
    "rewind",
    "rmdir",
    "rsort",
    "sapi_windows_cp_is_utf8",
    "sapi_windows_cp_set",
    "sapi_windows_generate_ctrl_event",
    "sapi_windows_set_ctrl_handler",
    "sapi_windows_vt100_support",
    "sem_acquire",
    "sem_release",
    "sem_remove",
    "session_decode",
    "session_destroy",
    "session_is_registered",
    "session_regenerate_id",
    "session_register",
    "session_set_save_handler",
    "session_start",
    "session_unregister",
    "set_magic_quotes_runtime",
    "set_socket_blocking",
    "set_time_limit",
    "setcookie",
    "setrawcookie",
    "settype",
    "shm_detach",
    "shm_has_var",
    "shm_put_var",
    "shm_remove",
    "shm_remove_var",
    "shmop_delete",
    "shuffle",
    "snmp_set_oid_numeric_print",
    "snmp_set_oid_output_format",
    "socket_atmark",
    "socket_bind",
    "socket_connect",
    "socket_create_pair",
    "socket_getpeername",
    "socket_getsockname",
    "socket_listen",
    "socket_set_block",
    "socket_set_blocking",
    "socket_set_nonblock",
    "socket_set_option",
    "socket_set_timeout",
    "socket_setopt",
    "socket_shutdown",
    "sodium_crypto_aead_aes256gcm_is_available",
    "sodium_crypto_auth_verify",
    "sodium_crypto_core_ristretto255_is_valid_point",
    "sodium_crypto_generichash_update",
    "sodium_crypto_pwhash_scryptsalsa208sha256_str_verify",
    "sodium_crypto_pwhash_str_needs_rehash",
    "sodium_crypto_pwhash_str_verify",
    "sodium_crypto_sign_verify_detached",
    "sodium_crypto_xof_shake128_update",
    "sodium_crypto_xof_shake256_update",
    "sodium_crypto_xof_turboshake128_update",
    "sodium_crypto_xof_turboshake256_update",
    "sort",
    "spl_autoload_register",
    "spl_autoload_unregister",
    "str_contains",
    "str_ends_with",
    "str_starts_with",
    "stream_context_set_option",
    "stream_context_set_options",
    "stream_context_set_params",
    "stream_filter_register",
    "stream_filter_remove",
    "stream_is_local",
    "stream_isatty",
    "stream_register_wrapper",
    "stream_set_blocking",
    "stream_set_timeout",
    "stream_socket_shutdown",
    "stream_supports_lock",
    "stream_wrapper_register",
    "stream_wrapper_restore",
    "stream_wrapper_unregister",
    "symlink",
    "syslog",
    "tidy_clean_repair",
    "tidy_diagnose",
    "tidy_is_xhtml",
    "tidy_is_xml",
    "time_sleep_until",
    "touch",
    "trait_exists",
    "trigger_error",
    "uasort",
    "uksort",
    "unlink",
    "use_soap_error_handler",
    "user_error",
    "usort",
    "xml_parser_free",
    "xml_parser_set_option",
    "xml_set_character_data_handler",
    "xml_set_default_handler",
    "xml_set_element_handler",
    "xml_set_end_namespace_decl_handler",
    "xml_set_external_entity_ref_handler",
    "xml_set_notation_decl_handler",
    "xml_set_object",
    "xml_set_processing_instruction_handler",
    "xml_set_start_namespace_decl_handler",
    "xml_set_unparsed_entity_decl_handler",
    "xmlwriter_end_attribute",
    "xmlwriter_end_cdata",
    "xmlwriter_end_comment",
    "xmlwriter_end_document",
    "xmlwriter_end_dtd",
    "xmlwriter_end_dtd_attlist",
    "xmlwriter_end_dtd_element",
    "xmlwriter_end_dtd_entity",
    "xmlwriter_end_element",
    "xmlwriter_end_pi",
    "xmlwriter_full_end_element",
    "xmlwriter_set_indent",
    "xmlwriter_set_indent_string",
    "xmlwriter_start_attribute",
    "xmlwriter_start_attribute_ns",
    "xmlwriter_start_cdata",
    "xmlwriter_start_comment",
    "xmlwriter_start_document",
    "xmlwriter_start_dtd",
    "xmlwriter_start_dtd_attlist",
    "xmlwriter_start_dtd_element",
    "xmlwriter_start_dtd_entity",
    "xmlwriter_start_element",
    "xmlwriter_start_element_ns",
    "xmlwriter_start_pi",
    "xmlwriter_text",
    "xmlwriter_write_attribute",
    "xmlwriter_write_attribute_ns",
    "xmlwriter_write_cdata",
    "xmlwriter_write_comment",
    "xmlwriter_write_dtd",
    "xmlwriter_write_dtd_attlist",
    "xmlwriter_write_dtd_element",
    "xmlwriter_write_dtd_entity",
    "xmlwriter_write_element",
    "xmlwriter_write_element_ns",
    "xmlwriter_write_pi",
    "xmlwriter_write_raw",
    "zip_entry_close",
    "zip_entry_open",
];

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, assert_rule_as};

    fn method(visibility: &str, return_type: &str, body: &str) -> String {
        format!(
            "<?php\nclass Repository\n{{\n    {visibility}function handle($field){return_type}\n    {{\n        {body}\n    }}\n}}"
        )
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&AddMethodNativeBoolCallReturnType::default(), source, expected);
    }

    fn check_for(rector_rule: &str, source: &str, expected: &str) {
        let mut rule = AddMethodNativeBoolCallReturnType::default();
        rule.only_rector_rules(&[rector_rule.to_string()]);
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn types_only_returns_mixed_with_a_literal_for_bool_from_const_and_strict_returns() {
        let strict = "if ($field) {\n            return true;\n        }\n        return is_string($field);";
        check_for(
            "BoolReturnTypeFromBooleanConstAndStrictReturnsRector",
            &method("public ", "", strict),
            &method("public ", ": bool", strict),
        );
        let only_strict = "return is_string($field);";
        check_for(
            "BoolReturnTypeFromBooleanConstAndStrictReturnsRector",
            &method("public ", "", only_strict),
            &method("public ", "", only_strict),
        );
    }

    #[test]
    fn types_only_returns_without_a_literal_for_bool_from_strict_returns() {
        let mixed = "if ($field) {\n            return true;\n        }\n        return is_string($field);";
        check_for(
            "BoolReturnTypeFromBooleanStrictReturnsRector",
            &method("public ", "", mixed),
            &method("public ", "", mixed),
        );
        let only_strict = "return is_string($field);";
        check_for(
            "BoolReturnTypeFromBooleanStrictReturnsRector",
            &method("public ", "", only_strict),
            &method("public ", ": bool", only_strict),
        );
    }

    #[test]
    fn types_bool_from_property_exists_on_a_protected_method() {
        check(
            &method("protected ", "", "return property_exists($entity, 'is_deleted');"),
            &method("protected ", ": bool", "return property_exists($entity, 'is_deleted');"),
        );
    }

    #[test]
    fn types_bool_from_in_array_on_a_public_method() {
        check(
            &method("public ", "", "return in_array($field, ['a', 'b'], true);"),
            &method("public ", ": bool", "return in_array($field, ['a', 'b'], true);"),
        );
    }

    #[test]
    fn types_bool_on_a_private_method() {
        check(
            &method("private ", "", "return is_string($field);"),
            &method("private ", ": bool", "return is_string($field);"),
        );
    }

    #[test]
    fn types_a_method_with_no_visibility_modifier_which_is_public_in_php() {
        check(
            &method("", "", "return is_numeric($field);"),
            &method("", ": bool", "return is_numeric($field);"),
        );
    }

    #[test]
    fn matches_a_root_qualified_and_differently_cased_name() {
        check(
            &method("public ", "", "return \\Method_Exists($this, $field);"),
            &method("public ", ": bool", "return \\Method_Exists($this, $field);"),
        );
    }

    #[test]
    fn types_bool_when_calls_mix_with_true_false_literals() {
        check(
            &method(
                "public ",
                "",
                "if (!$field) { return false; }\n        return array_key_exists($field, $this->data);",
            ),
            &method(
                "public ",
                ": bool",
                "if (!$field) { return false; }\n        return array_key_exists($field, $this->data);",
            ),
        );
    }

    #[test]
    fn types_bool_when_a_comparison_mixes_with_a_true_literal() {
        check(
            &method(
                "public ",
                "",
                "if ($field === []) { return true; }\n        return count($field) > 0;",
            ),
            &method(
                "public ",
                ": bool",
                "if ($field === []) { return true; }\n        return count($field) > 0;",
            ),
        );
    }

    #[test]
    fn types_bool_from_empty_isset_and_negation() {
        check(
            &method(
                "public ",
                "",
                "if (empty($field)) { return !$this->flag; }\n        return isset($field['a']);",
            ),
            &method(
                "public ",
                ": bool",
                "if (empty($field)) { return !$this->flag; }\n        return isset($field['a']);",
            ),
        );
    }

    #[test]
    fn leaves_untyped_when_a_literal_mixes_with_a_plain_variable() {
        check(
            &method("public ", "", "if ($field) { return true; }\n        return $field;"),
            &method("public ", "", "if ($field) { return true; }\n        return $field;"),
        );
    }

    #[test]
    fn leaves_a_method_returning_only_true_false_literals_untouched() {
        check(
            &method("public ", "", "if ($field) { return true; }\n        return false;"),
            &method("public ", "", "if ($field) { return true; }\n        return false;"),
        );
    }

    #[test]
    fn leaves_a_function_that_does_not_always_return_bool_untouched() {
        check(
            &method("public ", "", "return strpos($field, 'x');"),
            &method("public ", "", "return strpos($field, 'x');"),
        );
    }

    #[test]
    fn leaves_a_namespaced_function_untouched() {
        check(
            &method("public ", "", "return Foo\\is_string($field);"),
            &method("public ", "", "return Foo\\is_string($field);"),
        );
    }

    #[test]
    fn leaves_a_first_class_callable_untouched() {
        check(
            &method("public ", "", "return is_string(...);"),
            &method("public ", "", "return is_string(...);"),
        );
    }

    #[test]
    fn leaves_untyped_when_another_return_is_not_bool() {
        check(
            &method(
                "public ",
                "",
                "if ($field) { return null; }\n        return is_string($field);",
            ),
            &method(
                "public ",
                "",
                "if ($field) { return null; }\n        return is_string($field);",
            ),
        );
    }

    #[test]
    fn leaves_untyped_when_a_path_falls_through() {
        check(
            &method("public ", "", "if ($field) { return is_string($field); }"),
            &method("public ", "", "if ($field) { return is_string($field); }"),
        );
    }

    #[test]
    fn removes_a_docblock_holding_only_the_restated_return_bool() {
        check(
            r#"<?php
class Repository
{
    /**
     * @return bool
     */
    public function handle($field)
    {
        return is_string($field);
    }
}"#,
            r#"<?php
class Repository
{
    public function handle($field): bool
    {
        return is_string($field);
    }
}"#,
        );
    }

    #[test]
    fn removes_a_restated_return_boolean_and_keeps_the_other_tags() {
        check(
            r#"<?php
class Repository
{
    /**
     * @param string $field
     * @return boolean
     * @throws Exception
     */
    public function handle($field)
    {
        return is_string($field);
    }
}"#,
            r#"<?php
class Repository
{
    /**
     * @param string $field
     * @throws Exception
     */
    public function handle($field): bool
    {
        return is_string($field);
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_return_bool_tag_carrying_a_description() {
        check(
            r#"<?php
class Repository
{
    /**
     * @return bool true when the field is a string
     */
    public function handle($field)
    {
        return is_string($field);
    }
}"#,
            r#"<?php
class Repository
{
    /**
     * @return bool true when the field is a string
     */
    public function handle($field): bool
    {
        return is_string($field);
    }
}"#,
        );
    }

    #[test]
    fn keeps_the_return_bool_tag_on_a_method_left_untyped() {
        check(
            r#"<?php
class Repository
{
    /**
     * @return bool
     */
    public function handle($field)
    {
        return strpos($field, 'x');
    }
}"#,
            r#"<?php
class Repository
{
    /**
     * @return bool
     */
    public function handle($field)
    {
        return strpos($field, 'x');
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_public_method_a_same_file_subclass_overrides_untouched() {
        check(
            r#"<?php
class Repository
{
    public function has($field)
    {
        return is_string($field);
    }
}
class SpecialRepository extends Repository
{
    public function has($field)
    {
        return 1;
    }
}"#,
            r#"<?php
class Repository
{
    public function has($field)
    {
        return is_string($field);
    }
}
class SpecialRepository extends Repository
{
    public function has($field)
    {
        return 1;
    }
}"#,
        );
    }

    #[test]
    fn types_a_protected_method_a_trait_declares() {
        check(
            r#"<?php
trait HasTrait
{
    protected function has($field)
    {
        return is_string($field);
    }
}"#,
            r#"<?php
trait HasTrait
{
    protected function has($field): bool
    {
        return is_string($field);
    }
}"#,
        );
    }

    #[test]
    fn skips_below_php70() {
        let source = method("public ", "", "return is_string($field);");
        assert_rule_as(
            &AddMethodNativeBoolCallReturnType::new(Some(Version::new(5, 6))),
            Version::new(5, 6),
            &source,
            &source,
        );
    }

    #[test]
    fn bool_functions_are_sorted() {
        assert!(BOOL_FUNCTIONS.windows(2).all(|pair| pair[0] < pair[1]));
    }
    #[test]
    fn types_conditionally_declared_polyfill_functions() {
        let source = |return_type: &str| {
            format!(
                "<?php\nif (!function_exists('str_ends_with')) {{\n    function str_ends_with($haystack, $needle){return_type}\n    {{\n        return $needle !== '' && substr($haystack, -strlen($needle)) === (string)$needle;\n    }}\n}}\n\nfunction array_is_list(array $arr){return_type}\n{{\n    if ($arr === []) {{\n        return true;\n    }}\n    return array_keys($arr) === range(0, count($arr) - 1);\n}}"
            )
        };
        check(&source(""), &source(": bool"));
    }

    #[test]
    fn leaves_functions_falling_off_the_end_or_returning_only_literals_untouched() {
        let source = "<?php\nfunction maybe($a)\n{\n    if ($a) {\n        return $a === 1;\n    }\n}\n\nfunction always()\n{\n    return true;\n}\n\nfunction mixed($a)\n{\n    if ($a) {\n        return $a === 1;\n    }\n    return $a;\n}";
        check(source, source);
    }
}
