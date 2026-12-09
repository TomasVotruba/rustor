//! Replaces a null passed to a string parameter of a native function - `preg_split()`, `trim()`, `str_contains()`
//! and the rest of Rector's list - with an empty string, which PHP has always read null as, since PHP 8.1
//! deprecates null for these parameters. Only a `null` literal, or a variable assigned one and never written
//! again, counts as null.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{ExprFunctionCall, Node};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::literalvariable;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::nullargument;

/// Rewrites `trim(null)` to `trim('')`.
#[derive(Default)]
pub struct NullToStrictStringFuncCallArg {
    php_version: Option<Version>,
}

impl NullToStrictStringFuncCallArg {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        NullToStrictStringFuncCallArg {
            php_version: Some(php_version),
        }
    }
}

impl Rule for NullToStrictStringFuncCallArg {
    fn name(&self) -> &'static str {
        "null-to-strict-string-func-call-arg"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 1)))
        {
            return false;
        }

        let replaced = null_arguments(root);
        if replaced.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Node::ExprFunctionCall(call) = node else {
                return true;
            };
            let Some(indexes) = replaced.get(&call_address(call)) else {
                return true;
            };
            for (index, argument) in call.args.iter_mut().flatten().enumerate() {
                if let Node::Argument(argument) = argument
                    && indexes.contains(&index)
                {
                    nullargument::replace(arena, argument, nullargument::empty_string(arena));
                }
            }
            true
        });
        true
    }
}

fn call_address(call: &ExprFunctionCall<'_>) -> usize {
    std::ptr::from_ref(call) as usize
}

/// Maps each listed call, by address, to the indexes of its arguments holding null in a string parameter.
fn null_arguments(root: &Node<'_>) -> HashMap<usize, Vec<usize>> {
    // the variables known to hold null, per call shape - function, argument count and position - looked up
    // once a call of that shape passes one
    let mut null_variables: HashMap<(String, usize, usize), HashSet<usize>> = HashMap::new();
    let mut replaced: HashMap<usize, Vec<usize>> = HashMap::new();
    inspect(root, &mut |node| {
        let Node::ExprFunctionCall(call) = node else {
            return true;
        };
        let Some(part) = single_name_part(call.function.as_ref()) else {
            return true;
        };
        let function = text(part.value).to_lowercase();
        let Some(parameters) = string_parameters(&function) else {
            return true;
        };
        if nullargument::called(node, &function).is_none() {
            return true;
        }
        for &(name, position) in parameters {
            let Some(index) = nullargument::find_index(call, name, position) else {
                continue;
            };
            let Some(Node::Argument(argument)) = call.args.as_deref().and_then(|args| args.get(index)) else {
                continue;
            };
            let Some(expr) = argument.expr.as_ref() else {
                continue;
            };
            let holds_null = nullargument::is_null(expr)
                || match (expr, position) {
                    (Node::ExprVariable(variable), Some(position)) if nullargument::positional(call) => {
                        let count = call.args.as_deref().map_or(0, <[Node<'_>]>::len);
                        null_variables
                            .entry((function.clone(), count, position))
                            .or_insert_with(|| {
                                nullargument::variables(root, &function, count, position)
                                    .into_keys()
                                    .collect()
                            })
                            .contains(&literalvariable::address(variable))
                    }
                    _ => false,
                };
            if holds_null {
                replaced.entry(call_address(call)).or_default().push(index);
            }
        }
        true
    });
    replaced
}

/// The string parameters of a native function, lowercased, that PHP 8.1 deprecates passing null to, as
/// Rector's NameNullToStrictNullFunctionMap names them, positioned after the PHP signature. No position
/// means it shifts with an optional leading parameter.
fn string_parameters(function: &str) -> Option<&'static [(&'static str, Option<usize>)]> {
    let parameters: &'static [(&'static str, Option<usize>)] = match function {
        "preg_split" => &[("subject", Some(1))],
        "preg_match" => &[("subject", Some(1))],
        "preg_match_all" => &[("subject", Some(1))],
        "preg_filter" => &[("replacement", Some(1)), ("subject", Some(2))],
        "preg_replace" => &[("replacement", Some(1)), ("subject", Some(2))],
        "preg_replace_callback" => &[("subject", Some(2))],
        "preg_replace_callback_array" => &[("subject", Some(1))],
        "explode" => &[("string", Some(1))],
        "strlen" => &[("string", Some(0))],
        "str_contains" => &[("haystack", Some(0)), ("needle", Some(1))],
        "strtotime" => &[("datetime", Some(0))],
        "str_replace" => &[("subject", Some(2))],
        "substr_replace" => &[("string", Some(0)), ("replace", Some(1))],
        "str_ireplace" => &[("search", Some(0)), ("replace", Some(1)), ("subject", Some(2))],
        "substr" => &[("string", Some(0))],
        "str_starts_with" => &[("haystack", Some(0)), ("needle", Some(1))],
        "strtoupper" => &[("string", Some(0))],
        "strtolower" => &[("string", Some(0))],
        "strpos" => &[("haystack", Some(0)), ("needle", Some(1))],
        "stripos" => &[("haystack", Some(0)), ("needle", Some(1))],
        "json_decode" => &[("json", Some(0))],
        "urlencode" => &[("string", Some(0))],
        "urldecode" => &[("string", Some(0))],
        "rawurlencode" => &[("string", Some(0))],
        "rawurldecode" => &[("string", Some(0))],
        "base64_encode" => &[("string", Some(0))],
        "base64_decode" => &[("string", Some(0))],
        "utf8_encode" => &[("string", Some(0))],
        "utf8_decode" => &[("string", Some(0))],
        "bin2hex" => &[("string", Some(0))],
        "hex2bin" => &[("string", Some(0))],
        "hexdec" => &[("hex_string", Some(0))],
        "octdec" => &[("octal_string", Some(0))],
        "base_convert" => &[("num", Some(0))],
        "htmlspecialchars" => &[("string", Some(0))],
        "htmlspecialchars_decode" => &[("string", Some(0))],
        "html_entity_decode" => &[("string", Some(0))],
        "htmlentities" => &[("string", Some(0))],
        "addslashes" => &[("string", Some(0))],
        "addcslashes" => &[("string", Some(0)), ("characters", Some(1))],
        "stripslashes" => &[("string", Some(0))],
        "stripcslashes" => &[("string", Some(0))],
        "quotemeta" => &[("string", Some(0))],
        "quoted_printable_decode" => &[("string", Some(0))],
        "quoted_printable_encode" => &[("string", Some(0))],
        "escapeshellarg" => &[("arg", Some(0))],
        "curl_escape" => &[("string", Some(1))],
        "curl_unescape" => &[("string", Some(1))],
        "convert_uuencode" => &[("string", Some(0))],
        "setcookie" => &[("value", Some(1)), ("path", Some(3)), ("domain", Some(4))],
        "setrawcookie" => &[("value", Some(1)), ("path", Some(3)), ("domain", Some(4))],
        "zlib_encode" => &[("data", Some(0))],
        "gzdeflate" => &[("data", Some(0))],
        "gzencode" => &[("data", Some(0))],
        "gzcompress" => &[("data", Some(0))],
        "gzwrite" => &[("data", Some(1))],
        "gzputs" => &[("data", Some(1))],
        "deflate_add" => &[("data", Some(1))],
        "inflate_add" => &[("data", Some(1))],
        "unpack" => &[("format", Some(0)), ("string", Some(1))],
        "iconv_mime_encode" => &[("field_name", Some(0)), ("field_value", Some(1))],
        "iconv_mime_decode" => &[("string", Some(0))],
        "iconv" => &[
            ("from_encoding", Some(0)),
            ("to_encoding", Some(1)),
            ("string", Some(2)),
        ],
        "sodium_bin2hex" => &[("string", Some(0))],
        "sodium_hex2bin" => &[("string", Some(0)), ("ignore", Some(1))],
        "sodium_bin2base64" => &[("string", Some(0))],
        "sodium_base642bin" => &[("string", Some(0)), ("ignore", Some(2))],
        "mb_detect_encoding" => &[("string", Some(0))],
        "mb_encode_mimeheader" => &[("string", Some(0))],
        "mb_decode_mimeheader" => &[("string", Some(0))],
        "mb_encode_numericentity" => &[("string", Some(0))],
        "mb_decode_numericentity" => &[("string", Some(0))],
        "transliterator_transliterate" => &[("string", Some(1))],
        "mysqli_real_escape_string" => &[("string", Some(1))],
        "mysqli_escape_string" => &[("string", Some(1))],
        "ucfirst" => &[("string", Some(0))],
        "lcfirst" => &[("string", Some(0))],
        "ucwords" => &[("string", Some(0))],
        "trim" => &[("string", Some(0))],
        "ltrim" => &[("string", Some(0))],
        "rtrim" => &[("string", Some(0))],
        "chop" => &[("string", Some(0))],
        "str_rot13" => &[("string", Some(0))],
        "str_shuffle" => &[("string", Some(0))],
        "substr_count" => &[("haystack", Some(0)), ("needle", Some(1))],
        "strcoll" => &[("string1", Some(0)), ("string2", Some(1))],
        "str_split" => &[("string", Some(0))],
        "chunk_split" => &[("string", Some(0))],
        "wordwrap" => &[("string", Some(0))],
        "strrev" => &[("string", Some(0))],
        "str_repeat" => &[("string", Some(0))],
        "str_pad" => &[("string", Some(0))],
        "nl2br" => &[("string", Some(0))],
        "strip_tags" => &[("string", Some(0))],
        "hebrev" => &[("string", Some(0))],
        "iconv_substr" => &[("string", Some(0))],
        "mb_strtoupper" => &[("string", Some(0))],
        "mb_strtolower" => &[("string", Some(0))],
        "mb_convert_case" => &[("string", Some(0))],
        "mb_convert_kana" => &[("string", Some(0))],
        "mb_convert_encoding" => &[("string", Some(0))],
        "mb_scrub" => &[("string", Some(0))],
        "mb_substr" => &[("string", Some(0))],
        "mb_substr_count" => &[("haystack", Some(0)), ("needle", Some(1))],
        "mb_str_split" => &[("string", Some(0))],
        "mb_split" => &[("pattern", Some(0)), ("string", Some(1))],
        "sodium_pad" => &[("string", Some(0))],
        "grapheme_substr" => &[("string", Some(0))],
        "strrpos" => &[("haystack", Some(0)), ("needle", Some(1))],
        "strripos" => &[("haystack", Some(0)), ("needle", Some(1))],
        "iconv_strpos" => &[("haystack", Some(0)), ("needle", Some(1))],
        "iconv_strrpos" => &[("haystack", Some(0)), ("needle", Some(1))],
        "mb_strpos" => &[("haystack", Some(0)), ("needle", Some(1))],
        "mb_strrpos" => &[("haystack", Some(0)), ("needle", Some(1))],
        "mb_stripos" => &[("haystack", Some(0)), ("needle", Some(1))],
        "mb_strripos" => &[("haystack", Some(0)), ("needle", Some(1))],
        "grapheme_extract" => &[("haystack", Some(0))],
        "grapheme_strpos" => &[("haystack", Some(0)), ("needle", Some(1))],
        "grapheme_strrpos" => &[("haystack", Some(0)), ("needle", Some(1))],
        "grapheme_stripos" => &[("haystack", Some(0)), ("needle", Some(1))],
        "grapheme_strripos" => &[("haystack", Some(0)), ("needle", Some(1))],
        "strcmp" => &[("string1", Some(0)), ("string2", Some(1))],
        "strncmp" => &[("string1", Some(0)), ("string2", Some(1))],
        "strcasecmp" => &[("string1", Some(0)), ("string2", Some(1))],
        "strncasecmp" => &[("string1", Some(0)), ("string2", Some(1))],
        "strnatcmp" => &[("string1", Some(0)), ("string2", Some(1))],
        "strnatcasecmp" => &[("string1", Some(0)), ("string2", Some(1))],
        "substr_compare" => &[("haystack", Some(0)), ("needle", Some(1))],
        "str_ends_with" => &[("haystack", Some(0)), ("needle", Some(1))],
        "collator_compare" => &[("string1", Some(1)), ("string2", Some(2))],
        "collator_get_sort_key" => &[("string", Some(1))],
        "metaphone" => &[("string", Some(0))],
        "soundex" => &[("string", Some(0))],
        "levenshtein" => &[("string1", Some(0)), ("string2", Some(1))],
        "similar_text" => &[("string1", Some(0)), ("string2", Some(1))],
        "sodium_compare" => &[("string1", Some(0)), ("string2", Some(1))],
        "sodium_memcmp" => &[("string1", Some(0)), ("string2", Some(1))],
        "strstr" => &[("haystack", Some(0)), ("needle", Some(1))],
        "strchr" => &[("haystack", Some(0)), ("needle", Some(1))],
        "stristr" => &[("haystack", Some(0)), ("needle", Some(1))],
        "strrchr" => &[("haystack", Some(0)), ("needle", Some(1))],
        "strpbrk" => &[("string", Some(0)), ("characters", Some(1))],
        "strspn" => &[("string", Some(0)), ("characters", Some(1))],
        "strcspn" => &[("string", Some(0)), ("characters", Some(1))],
        "strtr" => &[("string", Some(0))],
        "strtok" => &[("string", Some(0))],
        "str_word_count" => &[("string", Some(0))],
        "count_chars" => &[("string", Some(0))],
        "iconv_strlen" => &[("string", Some(0))],
        "mb_strlen" => &[("string", Some(0))],
        "mb_strstr" => &[("haystack", Some(0)), ("needle", Some(1))],
        "mb_strrchr" => &[("haystack", Some(0)), ("needle", Some(1))],
        "mb_stristr" => &[("haystack", Some(0)), ("needle", Some(1))],
        "mb_strrichr" => &[("haystack", Some(0)), ("needle", Some(1))],
        "mb_strcut" => &[("string", Some(0))],
        "mb_strwidth" => &[("string", Some(0))],
        "mb_strimwidth" => &[("string", Some(0)), ("trim_marker", Some(3))],
        "grapheme_strlen" => &[("string", Some(0))],
        "grapheme_strstr" => &[("haystack", Some(0)), ("needle", Some(1))],
        "grapheme_stristr" => &[("haystack", Some(0)), ("needle", Some(1))],
        "preg_quote" => &[("str", Some(0))],
        "mb_ereg" => &[("pattern", Some(0)), ("string", Some(1))],
        "mb_eregi" => &[("pattern", Some(0)), ("string", Some(1))],
        "mb_ereg_replace" => &[("pattern", Some(0)), ("replacement", Some(1)), ("string", Some(2))],
        "mb_eregi_replace" => &[("pattern", Some(0)), ("replacement", Some(1)), ("string", Some(2))],
        "mb_ereg_replace_callback" => &[("pattern", Some(0)), ("string", Some(2))],
        "mb_ereg_match" => &[("pattern", Some(0)), ("string", Some(1))],
        "mb_ereg_search_init" => &[("string", Some(0))],
        "normalizer_normalize" => &[("string", Some(0))],
        "normalizer_is_normalized" => &[("string", Some(0))],
        "normalizer_get_raw_decomposition" => &[("string", Some(0))],
        "numfmt_parse" => &[("string", Some(1))],
        "hash" => &[("algo", Some(0)), ("data", Some(1))],
        "hash_hmac" => &[("algo", Some(0)), ("data", Some(1)), ("key", Some(2))],
        "hash_update" => &[("data", Some(1))],
        "hash_pbkdf2" => &[("algo", Some(0)), ("password", Some(1)), ("salt", Some(2))],
        "crc32" => &[("string", Some(0))],
        "md5" => &[("string", Some(0))],
        "sha1" => &[("string", Some(0))],
        "crypt" => &[("string", Some(0)), ("salt", Some(1))],
        "basename" => &[("path", Some(0))],
        "dirname" => &[("path", Some(0))],
        "pathinfo" => &[("path", Some(0))],
        "sscanf" => &[("string", Some(0))],
        "fwrite" => &[("data", Some(1))],
        "fputs" => &[("data", Some(1))],
        "output_add_rewrite_var" => &[("name", Some(0)), ("value", Some(1))],
        "parse_url" => &[("url", Some(0))],
        "parse_str" => &[("string", Some(0))],
        "mb_parse_str" => &[("string", Some(0))],
        "parse_ini_string" => &[("ini_string", Some(0))],
        "locale_accept_from_http" => &[("header", Some(0))],
        "msgfmt_parse" => &[("string", Some(1))],
        "msgfmt_parse_message" => &[("locale", Some(0)), ("pattern", Some(1)), ("message", Some(2))],
        "str_getcsv" => &[("string", Some(0))],
        "fgetcsv" => &[("escape", Some(4))],
        "fputcsv" => &[("escape", Some(4))],
        "password_hash" => &[("password", Some(0))],
        "password_verify" => &[("password", Some(0)), ("hash", Some(1))],
        "bcadd" => &[("num1", Some(0)), ("num2", Some(1))],
        "bcsub" => &[("num1", Some(0)), ("num2", Some(1))],
        "bcmul" => &[("num1", Some(0)), ("num2", Some(1))],
        "bcdiv" => &[("num1", Some(0)), ("num2", Some(1))],
        "bcmod" => &[("num1", Some(0)), ("num2", Some(1))],
        "bcpow" => &[("num", Some(0)), ("exponent", Some(1))],
        "bcpowmod" => &[("num", Some(0)), ("exponent", Some(1)), ("modulus", Some(2))],
        "bcsqrt" => &[("num", Some(0))],
        "bccomp" => &[("num1", Some(0)), ("num2", Some(1))],
        "simplexml_load_string" => &[("data", Some(0))],
        "xml_parse" => &[("data", Some(1))],
        "xml_parse_into_struct" => &[("data", Some(1))],
        "xml_parser_create_ns" => &[("separator", Some(1))],
        "xmlwriter_set_indent_string" => &[("indentation", Some(1))],
        "xmlwriter_write_attribute" => &[("name", Some(1)), ("value", Some(2))],
        "xmlwriter_write_attribute_ns" => &[("value", Some(4))],
        "xmlwriter_write_pi" => &[("target", Some(1)), ("content", Some(2))],
        "xmlwriter_write_cdata" => &[("content", Some(1))],
        "xmlwriter_text" => &[("content", Some(1))],
        "xmlwriter_write_raw" => &[("content", Some(1))],
        "xmlwriter_write_comment" => &[("content", Some(1))],
        "xmlwriter_write_dtd" => &[("name", Some(1))],
        "xmlwriter_write_dtd_element" => &[("name", Some(1)), ("content", Some(2))],
        "xmlwriter_write_dtd_attlist" => &[("name", Some(1)), ("content", Some(2))],
        "xmlwriter_write_dtd_entity" => &[("name", Some(1)), ("content", Some(2))],
        "sodium_crypto_aead_aes256gcm_encrypt" => &[
            ("message", Some(0)),
            ("additional_data", Some(1)),
            ("nonce", Some(2)),
            ("key", Some(3)),
        ],
        "sodium_crypto_aead_aes256gcm_decrypt" => &[
            ("ciphertext", Some(0)),
            ("additional_data", Some(1)),
            ("nonce", Some(2)),
            ("key", Some(3)),
        ],
        "sodium_crypto_aead_chacha20poly1305_encrypt" => &[
            ("message", Some(0)),
            ("additional_data", Some(1)),
            ("nonce", Some(2)),
            ("key", Some(3)),
        ],
        "sodium_crypto_aead_chacha20poly1305_decrypt" => &[
            ("ciphertext", Some(0)),
            ("additional_data", Some(1)),
            ("nonce", Some(2)),
            ("key", Some(3)),
        ],
        "sodium_crypto_aead_chacha20poly1305_ietf_encrypt" => &[
            ("message", Some(0)),
            ("additional_data", Some(1)),
            ("nonce", Some(2)),
            ("key", Some(3)),
        ],
        "sodium_crypto_aead_chacha20poly1305_ietf_decrypt" => &[
            ("ciphertext", Some(0)),
            ("additional_data", Some(1)),
            ("nonce", Some(2)),
            ("key", Some(3)),
        ],
        "sodium_crypto_aead_xchacha20poly1305_ietf_encrypt" => &[
            ("message", Some(0)),
            ("additional_data", Some(1)),
            ("nonce", Some(2)),
            ("key", Some(3)),
        ],
        "sodium_crypto_aead_xchacha20poly1305_ietf_decrypt" => &[
            ("ciphertext", Some(0)),
            ("additional_data", Some(1)),
            ("nonce", Some(2)),
            ("key", Some(3)),
        ],
        "sodium_crypto_auth" => &[("message", Some(0)), ("key", Some(1))],
        "sodium_crypto_auth_verify" => &[("mac", Some(0)), ("message", Some(1)), ("key", Some(2))],
        "sodium_crypto_box" => &[("message", Some(0)), ("nonce", Some(1)), ("key_pair", Some(2))],
        "sodium_crypto_box_seal" => &[("message", Some(0)), ("public_key", Some(1))],
        "sodium_crypto_generichash" => &[("message", Some(0))],
        "sodium_crypto_generichash_update" => &[("message", Some(1))],
        "sodium_crypto_secretbox" => &[("message", Some(0)), ("nonce", Some(1)), ("key", Some(2))],
        "sodium_crypto_secretstream_xchacha20poly1305_push" => &[("message", Some(1))],
        "sodium_crypto_secretstream_xchacha20poly1305_pull" => &[("ciphertext", Some(1))],
        "sodium_crypto_shorthash" => &[("message", Some(0)), ("key", Some(1))],
        "sodium_crypto_sign" => &[("message", Some(0)), ("secret_key", Some(1))],
        "sodium_crypto_sign_detached" => &[("message", Some(0))],
        "sodium_crypto_sign_open" => &[("signed_message", Some(0)), ("public_key", Some(1))],
        "sodium_crypto_sign_verify_detached" => {
            &[("signature", Some(0)), ("message", Some(1)), ("public_key", Some(2))]
        }
        "sodium_crypto_stream_xor" => &[("message", Some(0)), ("nonce", Some(1)), ("key", Some(2))],
        "sodium_crypto_stream_xchacha20_xor" => &[("message", Some(0)), ("nonce", Some(1)), ("key", Some(2))],
        "imagechar" => &[("char", Some(4))],
        "imagecharup" => &[("char", Some(4))],
        "imageftbbox" => &[("string", Some(3))],
        "imagefttext" => &[("text", Some(7))],
        "imagestring" => &[("string", Some(4))],
        "imagestringup" => &[("string", Some(4))],
        "imagettfbbox" => &[("string", Some(3))],
        "imagettftext" => &[("text", Some(7))],
        "stream_get_line" => &[("ending", Some(2))],
        "stream_socket_sendto" => &[("data", Some(1))],
        "socket_sendto" => &[("data", Some(1))],
        "socket_write" => &[("data", Some(1))],
        "socket_send" => &[("data", Some(1))],
        "mail" => &[("to", Some(0)), ("subject", Some(1)), ("message", Some(2))],
        "mb_send_mail" => &[("to", Some(0)), ("subject", Some(1)), ("message", Some(2))],
        "ctype_alnum" => &[("text", Some(0))],
        "ctype_alpha" => &[("text", Some(0))],
        "ctype_cntrl" => &[("text", Some(0))],
        "ctype_digit" => &[("text", Some(0))],
        "ctype_graph" => &[("text", Some(0))],
        "ctype_lower" => &[("text", Some(0))],
        "ctype_print" => &[("text", Some(0))],
        "ctype_punct" => &[("text", Some(0))],
        "ctype_space" => &[("text", Some(0))],
        "ctype_upper" => &[("text", Some(0))],
        "ctype_xdigit" => &[("text", Some(0))],
        "uniqid" => &[("prefix", Some(0))],
        "pg_escape_bytea" => &[("string", None)],
        "pg_escape_literal" => &[("string", None)],
        "pg_escape_string" => &[("string", None)],
        "pg_unescape_bytea" => &[("string", Some(0))],
        "pspell_add_to_personal" => &[("word", Some(1))],
        "pspell_add_to_session" => &[("word", Some(1))],
        "pspell_check" => &[("word", Some(1))],
        "pspell_config_create" => &[
            ("language", Some(0)),
            ("spelling", Some(1)),
            ("jargon", Some(2)),
            ("encoding", Some(3)),
        ],
        "pspell_new" => &[("spelling", Some(1)), ("jargon", Some(2)), ("encoding", Some(3))],
        "pspell_new_personal" => &[("spelling", Some(2)), ("jargon", Some(3)), ("encoding", Some(4))],
        "pspell_store_replacement" => &[("correct", Some(2))],
        "pspell_suggest" => &[("word", Some(1))],
        _ => return None,
    };
    Some(parameters)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&NullToStrictStringFuncCallArg::new(), source, expected);
    }

    #[test]
    fn replaces_a_null_subject() {
        check("<?php preg_split('#a#', null);", "<?php preg_split('#a#', '');");
    }

    #[test]
    fn replaces_every_null_string_argument() {
        check("<?php str_contains(null, NULL);", "<?php str_contains('', '');");
    }

    #[test]
    fn replaces_a_null_before_a_named_argument() {
        check(
            "<?php preg_split('#a#', null, flags: 0);",
            "<?php preg_split('#a#', '', flags: 0);",
        );
    }

    #[test]
    fn replaces_a_named_null_argument() {
        check(
            "<?php preg_split(subject: null, pattern: '#a#');",
            "<?php preg_split(subject: '', pattern: '#a#');",
        );
    }

    #[test]
    fn replaces_a_variable_holding_null() {
        check(
            "<?php function title() { $title = null; return trim($title); }",
            "<?php function title() { $title = null; return trim(''); }",
        );
    }

    #[test]
    fn matches_the_function_name_without_regard_to_case() {
        check("<?php strToLower(null);", "<?php strToLower('');");
    }

    #[test]
    fn replaces_a_named_argument_of_a_function_with_a_shifting_position() {
        check(
            "<?php pg_escape_string(string: null);",
            "<?php pg_escape_string(string: '');",
        );
    }

    #[test]
    fn keeps_a_positional_argument_of_a_function_with_a_shifting_position() {
        check(
            "<?php pg_escape_string($connection, null);",
            "<?php pg_escape_string($connection, null);",
        );
    }

    #[test]
    fn keeps_a_null_in_a_parameter_outside_the_list() {
        check(
            "<?php preg_split('#a#', $subject, null);",
            "<?php preg_split('#a#', $subject, null);",
        );
    }

    #[test]
    fn keeps_an_unknown_variable() {
        check(
            "<?php function run($subject) { return strtolower($subject); }",
            "<?php function run($subject) { return strtolower($subject); }",
        );
    }

    #[test]
    fn keeps_a_reassigned_variable() {
        check(
            "<?php function title() { $title = null; $title = 'a'; return trim($title); }",
            "<?php function title() { $title = null; $title = 'a'; return trim($title); }",
        );
    }

    #[test]
    fn keeps_a_first_class_callable() {
        check("<?php $trim = trim(...);", "<?php $trim = trim(...);");
    }

    #[test]
    fn keeps_an_unlisted_function() {
        check("<?php my_function(null);", "<?php my_function(null);");
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php trim(null);";
        assert_rule(
            &NullToStrictStringFuncCallArg::with_version(Version::new(8, 0)),
            source,
            source,
        );
    }
}
