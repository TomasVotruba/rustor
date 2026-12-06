//! Generated from the PhpStorm stubs PHPStan ships, ported from reco: the non-final native classes,
//! lowercased and sorted, with the methods they declare for PHP 8.4.

use super::{Class, Method, Parameter};

pub(super) static CLASSES: &[Class] = &[
    Class {
        name: "___phpstorm_helpers\\object",
        parent: "",
        methods: &[
            (
                "__call",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "arguments",
                            r#type: "array",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "__callstatic",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "arguments",
                            r#type: "array",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "__clone",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__debuginfo",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__destruct",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__get",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "__invoke",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__isset",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "__serialize",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__set",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "value",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "__set_state",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "an_array",
                        r#type: "array",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "__sleep",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__tostring",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__unserialize",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "array",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "__unset",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "__wakeup",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "___phpstorm_helpers\\ps_unreserve_prefix_static",
        parent: "",
        methods: &[],
    },
    Class {
        name: "___phpstorm_helpers\\ps_unreserve_prefix_this",
        parent: "",
        methods: &[],
    },
    Class {
        name: "appenditerator",
        parent: "iteratoriterator",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "append",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "iterator",
                        r#type: "\\Iterator",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "current",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getarrayiterator",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getinneriterator",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getiteratorindex",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "key",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "rewind",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "valid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "argumentcounterror",
        parent: "typeerror",
        methods: &[],
    },
    Class {
        name: "arithmeticerror",
        parent: "error",
        methods: &[],
    },
    Class {
        name: "arrayiterator",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "array",
                            r#type: "object|array",
                            default: "[]",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'object|array'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.0')]",
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "__debuginfo",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__serialize",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__unserialize",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "array",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "append",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "value",
                        r#type: "mixed",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "asort",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "flags",
                        r#type: "int",
                        default: "\\SORT_REGULAR",
                        by_reference: false,
                        variadic: false,
                        attributes: &["#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]"],
                    }],
                },
            ),
            (
                "count",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "current",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getarraycopy",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getflags",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "key",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "ksort",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "flags",
                        r#type: "int",
                        default: "\\SORT_REGULAR",
                        by_reference: false,
                        variadic: false,
                        attributes: &["#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]"],
                    }],
                },
            ),
            (
                "natcasesort",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "natsort",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "offsetexists",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "key",
                        r#type: "mixed",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "offsetget",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "key",
                        r#type: "mixed",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "offsetset",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "key",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "offsetunset",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "key",
                        r#type: "mixed",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "rewind",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "seek",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "offset",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "serialize",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "setflags",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "flags",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "uasort",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "callback",
                        r#type: "callable",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'callable'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "uksort",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "callback",
                        r#type: "callable",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'callable'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "unserialize",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "valid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "arrayobject",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "array",
                            r#type: "object|array",
                            default: "[]",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'object|array'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '5.3')]",
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "iteratorClass",
                            r#type: "string",
                            default: "\"ArrayIterator\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '5.3')]",
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "__debuginfo",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__serialize",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__unserialize",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "array",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "append",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "value",
                        r#type: "mixed",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "asort",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "flags",
                        r#type: "int",
                        default: "\\SORT_REGULAR",
                        by_reference: false,
                        variadic: false,
                        attributes: &["#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]"],
                    }],
                },
            ),
            (
                "count",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "exchangearray",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "array",
                        r#type: "object|array",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'object|array'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getarraycopy",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getflags",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getiterator",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getiteratorclass",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "ksort",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "flags",
                        r#type: "int",
                        default: "\\SORT_REGULAR",
                        by_reference: false,
                        variadic: false,
                        attributes: &["#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]"],
                    }],
                },
            ),
            (
                "natcasesort",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "natsort",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "offsetexists",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "key",
                        r#type: "mixed",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "offsetget",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "key",
                        r#type: "mixed",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "offsetset",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "key",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "offsetunset",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "key",
                        r#type: "mixed",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "serialize",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "setflags",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "flags",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setiteratorclass",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "iteratorClass",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "uasort",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "callback",
                        r#type: "callable",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'callable'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "uksort",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "callback",
                        r#type: "callable",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'callable'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "unserialize",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "assertionerror",
        parent: "error",
        methods: &[],
    },
    Class {
        name: "badfunctioncallexception",
        parent: "logicexception",
        methods: &[],
    },
    Class {
        name: "badmethodcallexception",
        parent: "badfunctioncallexception",
        methods: &[],
    },
    Class {
        name: "cachingiterator",
        parent: "iteratoriterator",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "iterator",
                            r#type: "\\Iterator",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "self::CALL_TOSTRING",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "__tostring",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "count",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "current",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getcache",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getflags",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getinneriterator",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "hasnext",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "key",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "offsetexists",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "key",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "offsetget",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "key",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "offsetset",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "key",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "value",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "offsetunset",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "key",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "rewind",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "setflags",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "flags",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "valid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "callbackfilteriterator",
        parent: "filteriterator",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "iterator",
                            r#type: "\\Iterator",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "callback",
                            r#type: "callable",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "accept",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "closedgeneratorexception",
        parent: "exception",
        methods: &[],
    },
    Class {
        name: "collator",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "locale",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "asort",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "array",
                            r#type: "array",
                            default: "",
                            by_reference: true,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                                "#[\\JetBrains\\PhpStorm\\ExpectedValues([\\Collator::SORT_REGULAR])]",
                            ],
                        },
                    ],
                },
            ),
            (
                "compare",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "string1",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "string2",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "create",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "locale",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getattribute",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "attribute",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "geterrorcode",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "geterrormessage",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getlocale",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "type",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            "#[\\JetBrains\\PhpStorm\\ExpectedValues([\\Locale::VALID_LOCALE, \\Locale::ACTUAL_LOCALE])]",
                        ],
                    }],
                },
            ),
            (
                "getsortkey",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "string",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getstrength",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "setattribute",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "attribute",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "setstrength",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "strength",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            "#[\\JetBrains\\PhpStorm\\ExpectedValues([\\Collator::PRIMARY])]",
                        ],
                    }],
                },
            ),
            (
                "sort",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "array",
                            r#type: "array",
                            default: "",
                            by_reference: true,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                                "#[\\JetBrains\\PhpStorm\\ExpectedValues([\\Collator::SORT_REGULAR])]",
                            ],
                        },
                    ],
                },
            ),
            (
                "sortwithsortkeys",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "array",
                        r#type: "array",
                        default: "",
                        by_reference: true,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "compileerror",
        parent: "error",
        methods: &[],
    },
    Class {
        name: "dateerror",
        parent: "error",
        methods: &[],
    },
    Class {
        name: "dateexception",
        parent: "exception",
        methods: &[],
    },
    Class {
        name: "dateinterval",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "duration",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "__serialize",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__set_state",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "array",
                        r#type: "array",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "__unserialize",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "array",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "__wakeup",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "createfromdatestring",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "datetime",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "format",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "format",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "dateinvalidoperationexception",
        parent: "dateexception",
        methods: &[],
    },
    Class {
        name: "dateinvalidtimezoneexception",
        parent: "dateexception",
        methods: &[],
    },
    Class {
        name: "datemalformedintervalstringexception",
        parent: "dateexception",
        methods: &[],
    },
    Class {
        name: "datemalformedperiodstringexception",
        parent: "dateexception",
        methods: &[],
    },
    Class {
        name: "datemalformedstringexception",
        parent: "dateexception",
        methods: &[],
    },
    Class {
        name: "dateobjecterror",
        parent: "dateerror",
        methods: &[],
    },
    Class {
        name: "dateperiod",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "isostr",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "options",
                            r#type: "",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "__serialize",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__set_state",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "array",
                        r#type: "array",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &["#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.3')]"],
                    }],
                },
            ),
            (
                "__unserialize",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "array",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "__wakeup",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "createfromiso8601string",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "specification",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "options",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "getdateinterval",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getenddate",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getiterator",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getrecurrences",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getstartdate",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "daterangeerror",
        parent: "dateerror",
        methods: &[],
    },
    Class {
        name: "datetime",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "datetime",
                            r#type: "string",
                            default: "'now'",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "timezone",
                            r#type: "?\\DateTimeZone",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'DateTimeZone|null'], default: 'DateTimeZone')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "__serialize",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__set_state",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "array",
                        r#type: "array",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "__unserialize",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "array",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "__wakeup",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "add",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "interval",
                        r#type: "\\DateInterval",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "createfromformat",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "format",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "datetime",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "timezone",
                            r#type: "?\\DateTimeZone",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'DateTimeZone|null'], default: 'DateTimeZone')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "createfromimmutable",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "object",
                        r#type: "\\DateTimeImmutable",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "createfrominterface",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "object",
                        r#type: "\\DateTimeInterface",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "createfromtimestamp",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "timestamp",
                        r#type: "int|float",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "diff",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "targetObject",
                            r#type: "\\DateTimeInterface",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'DateTimeInterface'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "absolute",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "format",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "format",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getlasterrors",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getmicrosecond",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getoffset",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "gettimestamp",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "gettimezone",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "modify",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "modifier",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setdate",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "year",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "month",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "day",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "setisodate",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "year",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "week",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "dayOfWeek",
                            r#type: "int",
                            default: "1",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "setmicrosecond",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "microsecond",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "settime",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "hour",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "minute",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "second",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "microsecond",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.1')]",
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "settimestamp",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "timestamp",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "settimezone",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "timezone",
                        r#type: "\\DateTimeZone",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'DateTimeZone'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "sub",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "interval",
                        r#type: "\\DateInterval",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "datetimeimmutable",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "datetime",
                            r#type: "string",
                            default: "\"now\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "timezone",
                            r#type: "?\\DateTimeZone",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'DateTimeZone|null'], default: 'DateTimeZone')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "__serialize",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__set_state",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "array",
                        r#type: "array",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "__unserialize",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "array",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "__wakeup",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "add",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "interval",
                        r#type: "\\DateInterval",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "createfromformat",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "format",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "datetime",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "timezone",
                            r#type: "?\\DateTimeZone",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'DateTimeZone|null'], default: 'DateTimeZone')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "createfrominterface",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "object",
                        r#type: "\\DateTimeInterface",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "createfrommutable",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "object",
                        r#type: "\\DateTime",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "createfromtimestamp",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "timestamp",
                        r#type: "int|float",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "diff",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "targetObject",
                            r#type: "\\DateTimeInterface",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'DateTimeInterface'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "absolute",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "format",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "format",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getlasterrors",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getmicrosecond",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getoffset",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "gettimestamp",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "gettimezone",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "modify",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "modifier",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setdate",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "year",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "month",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "day",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "setisodate",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "year",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "week",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "dayOfWeek",
                            r#type: "int",
                            default: "1",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "setmicrosecond",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "microsecond",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "settime",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "hour",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "minute",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "second",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "microsecond",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.1')]",
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "settimestamp",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "timestamp",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "settimezone",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "timezone",
                        r#type: "\\DateTimeZone",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "sub",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "interval",
                        r#type: "\\DateInterval",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "datetimezone",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "timezone",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "__serialize",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__set_state",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "array",
                        r#type: "array",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "__unserialize",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "array",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "__wakeup",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getlocation",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getname",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getoffset",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "datetime",
                        r#type: "\\DateTimeInterface",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "gettransitions",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "timestampBegin",
                            r#type: "int",
                            default: "\\PHP_INT_MIN",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.0')]",
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "timestampEnd",
                            r#type: "int",
                            default: "2147483647",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.0')]",
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "listabbreviations",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "listidentifiers",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "timezoneGroup",
                            r#type: "int",
                            default: "\\DateTimeZone::ALL",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "countryCode",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
        ],
    },
    Class {
        name: "directory",
        parent: "",
        methods: &[
            (
                "close",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "read",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "rewind",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "directoryiterator",
        parent: "splfileinfo",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "directory",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "current",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isdot",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "key",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "rewind",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "seek",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "offset",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "valid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "divisionbyzeroerror",
        parent: "arithmeticerror",
        methods: &[],
    },
    Class {
        name: "dom\\attr",
        parent: "dom\\node",
        methods: &[
            (
                "isid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "rename",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespaceURI",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "qualifiedName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
        ],
    },
    Class {
        name: "dom\\cdatasection",
        parent: "dom\\text",
        methods: &[],
    },
    Class {
        name: "dom\\characterdata",
        parent: "dom\\node",
        methods: &[
            (
                "after",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "\\Dom\\Node|string",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "appenddata",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "before",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "\\Dom\\Node|string",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "deletedata",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "offset",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "count",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "insertdata",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "offset",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "data",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "remove",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "replacedata",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "offset",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "count",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "data",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "replacewith",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "\\Dom\\Node|string",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "substringdata",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "offset",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "count",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
        ],
    },
    Class {
        name: "dom\\comment",
        parent: "dom\\characterdata",
        methods: &[],
    },
    Class {
        name: "dom\\document",
        parent: "dom\\node",
        methods: &[
            (
                "adoptnode",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "node",
                        r#type: "\\Dom\\Node",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "append",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "\\Dom\\Node|string",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "createattribute",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "localName",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "createattributens",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "qualifiedName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "createcdatasection",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "createcomment",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "createdocumentfragment",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "createelement",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "localName",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "createelementns",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "qualifiedName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "createprocessinginstruction",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "target",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "data",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "createtextnode",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "getelementbyid",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "elementId",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "getelementsbytagname",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "qualifiedName",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "getelementsbytagnamens",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "localName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "importlegacynode",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "node",
                            r#type: "\\DOMNode",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "deep",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "importnode",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "node",
                            r#type: "?\\Dom\\Node",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "deep",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "prepend",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "\\Dom\\Node|string",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "queryselector",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "selectors",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "queryselectorall",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "selectors",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "registernodeclass",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "baseClass",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "extendedClass",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "relaxngvalidate",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "filename",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "relaxngvalidatesource",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "source",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "replacechildren",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "\\Dom\\Node|string",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "schemavalidate",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "filename",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "schemavalidatesource",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "source",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
        ],
    },
    Class {
        name: "dom\\documentfragment",
        parent: "dom\\node",
        methods: &[
            (
                "append",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "\\Dom\\Node|string",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "appendxml",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "prepend",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "\\Dom\\Node|string",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "queryselector",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "selectors",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "queryselectorall",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "selectors",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "replacechildren",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "\\Dom\\Node|string",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "dom\\documenttype",
        parent: "dom\\node",
        methods: &[
            (
                "after",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "\\Dom\\Node|string",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "before",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "\\Dom\\Node|string",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "remove",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "replacewith",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "\\Dom\\Node|string",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "dom\\dtdnamednodemap",
        parent: "",
        methods: &[
            (
                "count",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getiterator",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getnameditem",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "qualifiedName",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "getnameditemns",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "localName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "item",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "index",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "dom\\element",
        parent: "dom\\node",
        methods: &[
            (
                "after",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "\\Dom\\Node|string",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "append",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "\\Dom\\Node|string",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "before",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "\\Dom\\Node|string",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "closest",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "selectors",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "getattribute",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "qualifiedName",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "getattributenames",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getattributenode",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "qualifiedName",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "getattributenodens",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "localName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "getattributens",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "localName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "getdescendantnamespaces",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getelementsbytagname",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "qualifiedName",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "getelementsbytagnamens",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "localName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "getinscopenamespaces",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "hasattribute",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "qualifiedName",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "hasattributens",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "localName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "hasattributes",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "insertadjacentelement",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "where",
                            r#type: "\\Dom\\AdjacentPosition",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "element",
                            r#type: "\\Dom\\Element",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "insertadjacenttext",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "where",
                            r#type: "\\Dom\\AdjacentPosition",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "data",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "matches",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "selectors",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "prepend",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "\\Dom\\Node|string",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "queryselector",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "selectors",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "queryselectorall",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "selectors",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "remove",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "removeattribute",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "qualifiedName",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "removeattributenode",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "attr",
                        r#type: "\\Dom\\Attr",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "removeattributens",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "localName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "rename",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespaceURI",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "qualifiedName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "replacechildren",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "\\Dom\\Node|string",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "replacewith",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "\\Dom\\Node|string",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "setattribute",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "qualifiedName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "value",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "setattributenode",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "attr",
                        r#type: "\\Dom\\Attr",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "setattributenodens",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "attr",
                        r#type: "\\Dom\\Attr",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "setattributens",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "qualifiedName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "value",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "setidattribute",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "qualifiedName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "isId",
                            r#type: "bool",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "setidattributenode",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "attr",
                            r#type: "\\Dom\\Attr",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "isId",
                            r#type: "bool",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "setidattributens",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "qualifiedName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "isId",
                            r#type: "bool",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "toggleattribute",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "qualifiedName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "force",
                            r#type: "?bool",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
        ],
    },
    Class {
        name: "dom\\entity",
        parent: "dom\\node",
        methods: &[],
    },
    Class {
        name: "dom\\entityreference",
        parent: "dom\\node",
        methods: &[],
    },
    Class {
        name: "dom\\htmlcollection",
        parent: "",
        methods: &[
            (
                "count",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getiterator",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "item",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "index",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "nameditem",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "key",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "dom\\htmlelement",
        parent: "dom\\element",
        methods: &[],
    },
    Class {
        name: "dom\\implementation",
        parent: "",
        methods: &[
            (
                "createdocument",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "qualifiedName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "doctype",
                            r#type: "?\\Dom\\DocumentType",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "createdocumenttype",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "qualifiedName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "publicId",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "systemId",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "createhtmldocument",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "title",
                        r#type: "?string",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "dom\\namednodemap",
        parent: "",
        methods: &[
            (
                "count",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getiterator",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getnameditem",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "qualifiedName",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "getnameditemns",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "localName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "item",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "index",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "dom\\node",
        parent: "",
        methods: &[
            (
                "__sleep",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__wakeup",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "appendchild",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "node",
                        r#type: "\\Dom\\Node",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "c14n",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "exclusive",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "withComments",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "xpath",
                            r#type: "?array",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "nsPrefixes",
                            r#type: "?array",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "c14nfile",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "uri",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "exclusive",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "withComments",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "xpath",
                            r#type: "?array",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "nsPrefixes",
                            r#type: "?array",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "clonenode",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "deep",
                        r#type: "bool",
                        default: "false",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "comparedocumentposition",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "other",
                        r#type: "\\Dom\\Node",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "contains",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "other",
                        r#type: "?\\Dom\\Node",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "getlineno",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getnodepath",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getrootnode",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "options",
                        r#type: "array",
                        default: "[]",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "haschildnodes",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "insertbefore",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "node",
                            r#type: "\\Dom\\Node",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "child",
                            r#type: "?\\Dom\\Node",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "isdefaultnamespace",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "namespace",
                        r#type: "?string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "isequalnode",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "otherNode",
                        r#type: "?\\Dom\\Node",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "issamenode",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "otherNode",
                        r#type: "?\\Dom\\Node",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "lookupnamespaceuri",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "prefix",
                        r#type: "?string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "lookupprefix",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "namespace",
                        r#type: "?string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "normalize",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "removechild",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "child",
                        r#type: "\\Dom\\Node",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "replacechild",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "node",
                            r#type: "\\Dom\\Node",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "child",
                            r#type: "\\Dom\\Node",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
        ],
    },
    Class {
        name: "dom\\nodelist",
        parent: "",
        methods: &[
            (
                "count",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getiterator",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "item",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "index",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "dom\\notation",
        parent: "dom\\node",
        methods: &[],
    },
    Class {
        name: "dom\\processinginstruction",
        parent: "dom\\characterdata",
        methods: &[],
    },
    Class {
        name: "dom\\text",
        parent: "dom\\characterdata",
        methods: &[(
            "splittext",
            Method {
                visibility: "public",
                params: &[Parameter {
                    name: "offset",
                    r#type: "int",
                    default: "",
                    by_reference: false,
                    variadic: false,
                    attributes: &[],
                }],
            },
        )],
    },
    Class {
        name: "domainexception",
        parent: "logicexception",
        methods: &[],
    },
    Class {
        name: "domattr",
        parent: "domnode",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "string",
                            default: "''",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "isid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "domcdatasection",
        parent: "domtext",
        methods: &[(
            "__construct",
            Method {
                visibility: "public",
                params: &[Parameter {
                    name: "data",
                    r#type: "string",
                    default: "",
                    by_reference: false,
                    variadic: false,
                    attributes: &[
                        "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                    ],
                }],
            },
        )],
    },
    Class {
        name: "domcharacterdata",
        parent: "domnode",
        methods: &[
            (
                "after",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "appenddata",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "before",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "deletedata",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "offset",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "count",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "insertdata",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "offset",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "data",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "remove",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "replacedata",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "offset",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "count",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "data",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "replacewith",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "substringdata",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "offset",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "count",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
        ],
    },
    Class {
        name: "domcomment",
        parent: "domcharacterdata",
        methods: &[(
            "__construct",
            Method {
                visibility: "public",
                params: &[Parameter {
                    name: "data",
                    r#type: "string",
                    default: "''",
                    by_reference: false,
                    variadic: false,
                    attributes: &[
                        "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                    ],
                }],
            },
        )],
    },
    Class {
        name: "domdocument",
        parent: "domnode",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "version",
                            r#type: "string",
                            default: "'1.0'",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "encoding",
                            r#type: "string",
                            default: "''",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "adoptnode",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "node",
                        r#type: "\\DOMNode",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "append",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "createattribute",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "localName",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "createattributens",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "qualifiedName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "createcdatasection",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "createcomment",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "createdocumentfragment",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "createelement",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "localName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "string",
                            default: "''",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "createelementns",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "qualifiedName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "string",
                            default: "''",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "createentityreference",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "createprocessinginstruction",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "target",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "data",
                            r#type: "string",
                            default: "''",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.4')]",
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "createtextnode",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getelementbyid",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "elementId",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getelementsbytagname",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "qualifiedName",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getelementsbytagnamens",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "localName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "importnode",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "node",
                            r#type: "\\DOMNode",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "deep",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.4')]",
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "load",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "filename",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "options",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "loadhtml",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "source",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "options",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "loadhtmlfile",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "filename",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "options",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "loadxml",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "source",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "options",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "normalizedocument",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "prepend",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "registernodeclass",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "baseClass",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "extendedClass",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "relaxngvalidate",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "filename",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "relaxngvalidatesource",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "source",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "replacechildren",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "save",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "filename",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "options",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "savehtml",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "node",
                        r#type: "?\\DOMNode",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'DOMNode|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "savehtmlfile",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "filename",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "savexml",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "node",
                            r#type: "?\\DOMNode",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['7.1' => 'DOMNode|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "options",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.0')]",
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "schemavalidate",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "filename",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "schemavalidatesource",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "source",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "validate",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "xinclude",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "options",
                        r#type: "int",
                        default: "0",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "domdocumentfragment",
        parent: "domnode",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "append",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "appendxml",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "prepend",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "replacechildren",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "domdocumenttype",
        parent: "domnode",
        methods: &[],
    },
    Class {
        name: "domelement",
        parent: "domnode",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "qualifiedName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "namespace",
                            r#type: "string",
                            default: "''",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "after",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "append",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "before",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "getattribute",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "qualifiedName",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getattributenames",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getattributenode",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "qualifiedName",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getattributenodens",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "localName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getattributens",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "localName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getelementsbytagname",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "qualifiedName",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getelementsbytagnamens",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "localName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "hasattribute",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "qualifiedName",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "hasattributens",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "localName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "insertadjacentelement",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "where",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "element",
                            r#type: "\\DOMElement",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "insertadjacenttext",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "where",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "data",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "prepend",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "remove",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "removeattribute",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "qualifiedName",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "removeattributenode",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "attr",
                        r#type: "\\DOMAttr",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "removeattributens",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "localName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "replacechildren",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "replacewith",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "nodes",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "setattribute",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "qualifiedName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "setattributenode",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "attr",
                        r#type: "\\DOMAttr",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "setattributenodens",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "attr",
                        r#type: "\\DOMAttr",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "setattributens",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "qualifiedName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "setidattribute",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "qualifiedName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "isId",
                            r#type: "bool",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "setidattributenode",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "attr",
                            r#type: "\\DOMAttr",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "isId",
                            r#type: "bool",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "setidattributens",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespace",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "qualifiedName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "isId",
                            r#type: "bool",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "toggleattribute",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "qualifiedName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "force",
                            r#type: "?bool",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
        ],
    },
    Class {
        name: "domentity",
        parent: "domnode",
        methods: &[],
    },
    Class {
        name: "domentityreference",
        parent: "domnode",
        methods: &[(
            "__construct",
            Method {
                visibility: "public",
                params: &[Parameter {
                    name: "name",
                    r#type: "string",
                    default: "",
                    by_reference: false,
                    variadic: false,
                    attributes: &[
                        "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                    ],
                }],
            },
        )],
    },
    Class {
        name: "domimplementation",
        parent: "",
        methods: &[
            (
                "createdocument",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]",
                            ],
                        },
                        Parameter {
                            name: "qualifiedName",
                            r#type: "string",
                            default: "''",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]",
                            ],
                        },
                        Parameter {
                            name: "doctype",
                            r#type: "?\\DOMDocumentType",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.4')]",
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'DOMDocumentType|null'], default: 'DOMDocumentType')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "createdocumenttype",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "qualifiedName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "publicId",
                            r#type: "string",
                            default: "''",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]",
                            ],
                        },
                        Parameter {
                            name: "systemId",
                            r#type: "string",
                            default: "''",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "hasfeature",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "feature",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "version",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
        ],
    },
    Class {
        name: "domnamednodemap",
        parent: "",
        methods: &[
            (
                "count",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getiterator",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getnameditem",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "qualifiedName",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getnameditemns",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]",
                            ],
                        },
                        Parameter {
                            name: "localName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "item",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "index",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.1')]",
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "domnamespacenode",
        parent: "",
        methods: &[
            (
                "__sleep",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__wakeup",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "domnode",
        parent: "",
        methods: &[
            (
                "__sleep",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__wakeup",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "appendchild",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "node",
                        r#type: "\\DOMNode",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "c14n",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "exclusive",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "withComments",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "xpath",
                            r#type: "?array",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['7.1' => 'array|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "nsPrefixes",
                            r#type: "?array",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['7.1' => 'array|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "c14nfile",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "uri",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "exclusive",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "withComments",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "xpath",
                            r#type: "?array",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['7.1' => 'array|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "nsPrefixes",
                            r#type: "?array",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['7.1' => 'array|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "clonenode",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "deep",
                        r#type: "bool",
                        default: "false",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.0')]",
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "comparedocumentposition",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "other",
                        r#type: "\\DOMNode",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "contains",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "other",
                        r#type: "\\DOMNode|\\DOMNameSpaceNode|null",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "getlineno",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getnodepath",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getrootnode",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "options",
                        r#type: "?array",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "hasattributes",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "haschildnodes",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "insertbefore",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "node",
                            r#type: "\\DOMNode",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "child",
                            r#type: "?\\DOMNode",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'DOMNode|null'], default: 'DOMNode')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "isdefaultnamespace",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "namespace",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "isequalnode",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "otherNode",
                        r#type: "?\\DOMNode",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.3' => 'DOMNode|null'], default: 'DOMNode')]",
                        ],
                    }],
                },
            ),
            (
                "issamenode",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "otherNode",
                        r#type: "\\DOMNode",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "issupported",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "feature",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "version",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "lookupnamespaceuri",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "prefix",
                        r#type: "?string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "lookupprefix",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "namespace",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "normalize",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "removechild",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "child",
                        r#type: "\\DOMNode",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "replacechild",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "node",
                            r#type: "\\DOMNode",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "child",
                            r#type: "\\DOMNode",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
        ],
    },
    Class {
        name: "domnodelist",
        parent: "",
        methods: &[
            (
                "count",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getiterator",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "item",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "index",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "domnotation",
        parent: "domnode",
        methods: &[],
    },
    Class {
        name: "domprocessinginstruction",
        parent: "domnode",
        methods: &[(
            "__construct",
            Method {
                visibility: "public",
                params: &[
                    Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    },
                    Parameter {
                        name: "value",
                        r#type: "string",
                        default: "''",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    },
                ],
            },
        )],
    },
    Class {
        name: "domstringextend",
        parent: "",
        methods: &[
            (
                "findoffset16",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "offset32",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "findoffset32",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "offset16",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "domstringlist",
        parent: "",
        methods: &[(
            "item",
            Method {
                visibility: "public",
                params: &[Parameter {
                    name: "index",
                    r#type: "",
                    default: "",
                    by_reference: false,
                    variadic: false,
                    attributes: &[],
                }],
            },
        )],
    },
    Class {
        name: "domtext",
        parent: "domcharacterdata",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "string",
                        default: "''",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "iselementcontentwhitespace",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "iswhitespaceinelementcontent",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "splittext",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "offset",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "domxpath",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "document",
                            r#type: "\\DOMDocument",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "registerNodeNS",
                            r#type: "bool",
                            default: "true",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "evaluate",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "expression",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                                "#[\\JetBrains\\PhpStorm\\Language('XPath')]",
                            ],
                        },
                        Parameter {
                            name: "contextNode",
                            r#type: "?\\DOMNode",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'DOMNode|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "registerNodeNS",
                            r#type: "bool",
                            default: "true",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "query",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "expression",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                                "#[\\JetBrains\\PhpStorm\\Language('XPath')]",
                            ],
                        },
                        Parameter {
                            name: "contextNode",
                            r#type: "?\\DOMNode",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'DOMNode|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "registerNodeNS",
                            r#type: "bool",
                            default: "true",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "quote",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "str",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "registernamespace",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "prefix",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "namespace",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "registerphpfunctionns",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespaceURI",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "callable",
                            r#type: "callable",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "registerphpfunctions",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "restrict",
                        r#type: "string|array|null",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|array|null'], default: '')]",
                        ],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "emptyiterator",
        parent: "",
        methods: &[
            (
                "current",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "key",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "rewind",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "valid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "error",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "message",
                            r#type: "string",
                            default: "\"\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "code",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "previous",
                            r#type: "?\\Throwable",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'Throwable|null'], default: 'Throwable')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "__tostring",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__wakeup",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getcode",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getfile",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getline",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getmessage",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getprevious",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "gettrace",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "gettraceasstring",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "errorexception",
        parent: "exception",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "message",
                            r#type: "string",
                            default: "\"\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "code",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "severity",
                            r#type: "int",
                            default: "1",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "filename",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "line",
                            r#type: "?int",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "previous",
                            r#type: "?\\Throwable",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'Throwable|null'], default: 'Throwable')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getseverity",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "exception",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "message",
                            r#type: "string",
                            default: "\"\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "code",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "previous",
                            r#type: "?\\Throwable",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'Throwable|null'], default: 'Throwable')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "__tostring",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__wakeup",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getcode",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getfile",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getline",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getmessage",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getprevious",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "gettrace",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "gettraceasstring",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "filesystemiterator",
        parent: "directoryiterator",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "directory",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "\\FilesystemIterator::KEY_AS_PATHNAME | \\FilesystemIterator::CURRENT_AS_FILEINFO | \\FilesystemIterator::SKIP_DOTS",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "current",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getflags",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "key",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "rewind",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "setflags",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "flags",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &["#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]"],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "filteriterator",
        parent: "iteratoriterator",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "iterator",
                        r#type: "\\Iterator",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "accept",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "current",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getinneriterator",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "key",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "rewind",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "valid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "globiterator",
        parent: "filesystemiterator",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "pattern",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "\\FilesystemIterator::KEY_AS_PATHNAME | \\FilesystemIterator::CURRENT_AS_FILEINFO",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "count",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "infiniteiterator",
        parent: "iteratoriterator",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "iterator",
                        r#type: "\\Iterator",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "intlbreakiterator",
        parent: "",
        methods: &[
            (
                "createcharacterinstance",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "locale",
                        r#type: "?string",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "createcodepointinstance",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "createlineinstance",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "locale",
                        r#type: "?string",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "createsentenceinstance",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "locale",
                        r#type: "?string",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "createtitleinstance",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "locale",
                        r#type: "?string",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "createwordinstance",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "locale",
                        r#type: "?string",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "current",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "first",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "following",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "offset",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "geterrorcode",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "geterrormessage",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getiterator",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getlocale",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "type",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getpartsiterator",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "type",
                        r#type: "string",
                        default: "\\IntlPartsIterator::KEY_SEQUENTIAL",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.6' => 'int', '8.0' => 'string'], default: '')]",
                            "#[\\JetBrains\\PhpStorm\\ExpectedValues([\\IntlPartsIterator::KEY_SEQUENTIAL, \\IntlPartsIterator::KEY_LEFT, \\IntlPartsIterator::KEY_RIGHT])]",
                        ],
                    }],
                },
            ),
            (
                "gettext",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isboundary",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "offset",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "last",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "offset",
                        r#type: "?int",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "preceding",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "offset",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "previous",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "settext",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "text",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "intlcalendar",
        parent: "",
        methods: &[
            (
                "add",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "field",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "after",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "other",
                        r#type: "\\IntlCalendar",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "before",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "other",
                        r#type: "\\IntlCalendar",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "clear",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "field",
                        r#type: "?int",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "createinstance",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "timezone",
                            r#type: "",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.5' => 'IntlTimeZone|DateTimeZone|string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "locale",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "equals",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "other",
                        r#type: "\\IntlCalendar",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'IntlCalendar'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "fielddifference",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "timestamp",
                            r#type: "float",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'float'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "field",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "fromdatetime",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "datetime",
                            r#type: "\\DateTime|string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'DateTime|string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "locale",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "get",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "field",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getactualmaximum",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "field",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getactualminimum",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "field",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getavailablelocales",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getdayofweektype",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "dayOfWeek",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "geterrorcode",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "geterrormessage",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getfirstdayofweek",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getgreatestminimum",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "field",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getkeywordvaluesforlocale",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "keyword",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "locale",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "onlyCommon",
                            r#type: "bool",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getleastmaximum",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "field",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getlocale",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "type",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getmaximum",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "field",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getminimaldaysinfirstweek",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getminimum",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "field",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getnow",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getrepeatedwalltimeoption",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getskippedwalltimeoption",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "gettime",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "gettimezone",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "gettype",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getweekendtransition",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "dayOfWeek",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "indaylighttime",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isequivalentto",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "other",
                        r#type: "\\IntlCalendar",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "islenient",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isweekend",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "timestamp",
                        r#type: "?float",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'float|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "ps_unreserve_prefix_isset",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "field",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "roll",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "field",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "set",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "field",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "value",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "setdate",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "year",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "month",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "dayOfMonth",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "setdatetime",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "year",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "month",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "dayOfMonth",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "hour",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "minute",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "second",
                            r#type: "?int",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "setfirstdayofweek",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "dayOfWeek",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setlenient",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "lenient",
                        r#type: "bool",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setminimaldaysinfirstweek",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "days",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setrepeatedwalltimeoption",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "option",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setskippedwalltimeoption",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "option",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "settime",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "timestamp",
                        r#type: "float",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'float'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "settimezone",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "timezone",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.5' => 'IntlTimeZone|DateTimeZone|string|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "todatetime",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "intlchar",
        parent: "",
        methods: &[
            (
                "charage",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "chardigitvalue",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "chardirection",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "charfromname",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "type",
                            r#type: "int",
                            default: "\\IntlChar::UNICODE_CHAR_NAME",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "charmirror",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "charname",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "codepoint",
                            r#type: "int|string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "type",
                            r#type: "int",
                            default: "\\IntlChar::UNICODE_CHAR_NAME",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "chartype",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "chr",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "digit",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "codepoint",
                            r#type: "int|string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "base",
                            r#type: "int",
                            default: "10",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "enumcharnames",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "start",
                            r#type: "int|string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "end",
                            r#type: "int|string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "callback",
                            r#type: "callable",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'callable'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "type",
                            r#type: "int",
                            default: "\\IntlChar::UNICODE_CHAR_NAME",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "enumchartypes",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "callback",
                        r#type: "callable",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &["#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]"],
                    }],
                },
            ),
            (
                "foldcase",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "codepoint",
                            r#type: "int|string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "options",
                            r#type: "int",
                            default: "\\IntlChar::FOLD_CASE_DEFAULT",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "fordigit",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "digit",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "base",
                            r#type: "int",
                            default: "10",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getbidipairedbracket",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getblockcode",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getcombiningclass",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getfc_nfkc_closure",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getintpropertymaxvalue",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "property",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getintpropertyminvalue",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "property",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getintpropertyvalue",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "codepoint",
                            r#type: "int|string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "property",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getnumericvalue",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getpropertyenum",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "alias",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getpropertyname",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "property",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "type",
                            r#type: "int",
                            default: "\\IntlChar::LONG_PROPERTY_NAME",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getpropertyvalueenum",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "property",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getpropertyvaluename",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "property",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "type",
                            r#type: "int",
                            default: "\\IntlChar::LONG_PROPERTY_NAME",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getunicodeversion",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "hasbinaryproperty",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "codepoint",
                            r#type: "int|string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "property",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "isalnum",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "isalpha",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "isbase",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "isblank",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "iscntrl",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "isdefined",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "isdigit",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "isgraph",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "isidignorable",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "isidpart",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "isidstart",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "isisocontrol",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "isjavaidpart",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "isjavaidstart",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "isjavaspacechar",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "islower",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "ismirrored",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "isprint",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "ispunct",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "isspace",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "istitle",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "isualphabetic",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "isulowercase",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "isupper",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "isuuppercase",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "isuwhitespace",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "iswhitespace",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "isxdigit",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "ord",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "character",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "tolower",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "totitle",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "toupper",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "codepoint",
                        r#type: "int|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                        ],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "intlcodepointbreakiterator",
        parent: "intlbreakiterator",
        methods: &[(
            "getlastcodepoint",
            Method {
                visibility: "public",
                params: &[],
            },
        )],
    },
    Class {
        name: "intldateformatter",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "locale",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "dateType",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.1')]",
                            ],
                        },
                        Parameter {
                            name: "timeType",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.1')]",
                            ],
                        },
                        Parameter {
                            name: "timezone",
                            r#type: "",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.5' => 'IntlTimeZone|DateTimeZone|string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "calendar",
                            r#type: "",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "pattern",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "create",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "locale",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "dateType",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.1')]",
                            ],
                        },
                        Parameter {
                            name: "timeType",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.1')]",
                            ],
                        },
                        Parameter {
                            name: "timezone",
                            r#type: "",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.5' => 'IntlTimeZone|DateTimeZone|string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "calendar",
                            r#type: "\\IntlCalendar|int|null",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'IntlCalendar|int|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "pattern",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "format",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "datetime",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &["#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]"],
                    }],
                },
            ),
            (
                "formatobject",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "datetime",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "format",
                            r#type: "",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "locale",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getcalendar",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getcalendarobject",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getdatetype",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "geterrorcode",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "geterrormessage",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getlocale",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "type",
                        r#type: "int",
                        default: "0",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]",
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getpattern",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "gettimetype",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "gettimezone",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "gettimezoneid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "islenient",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "localtime",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "string",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "offset",
                            r#type: "",
                            default: "null",
                            by_reference: true,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "parse",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "string",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "offset",
                            r#type: "",
                            default: "null",
                            by_reference: true,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "parsetocalendar",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "string",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "offset",
                            r#type: "",
                            default: "null",
                            by_reference: true,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "setcalendar",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "calendar",
                        r#type: "\\IntlCalendar|int|null",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'IntlCalendar|int|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setlenient",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "lenient",
                        r#type: "bool",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setpattern",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "pattern",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "settimezone",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "timezone",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.5' => 'IntlTimeZone|DateTimeZone|string|null'], default: '')]",
                        ],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "intldatepatterngenerator",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "locale",
                        r#type: "?string",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "create",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "locale",
                        r#type: "?string",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "getbestpattern",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "skeleton",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "intlexception",
        parent: "exception",
        methods: &[],
    },
    Class {
        name: "intlgregoriancalendar",
        parent: "intlcalendar",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "timezoneOrYear",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "localeOrMonth",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "day",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "hour",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "minute",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "second",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "createfromdate",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "year",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "month",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "dayOfMonth",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "createfromdatetime",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "year",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "month",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "dayOfMonth",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "hour",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "minute",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "second",
                            r#type: "?int",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "getgregorianchange",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isleapyear",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "year",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setgregorianchange",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "timestamp",
                        r#type: "float",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'float'], default: '')]",
                        ],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "intliterator",
        parent: "",
        methods: &[
            (
                "current",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "key",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "rewind",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "valid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "intlpartsiterator",
        parent: "intliterator",
        methods: &[
            (
                "getbreakiterator",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getrulestatus",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "intlrulebasedbreakiterator",
        parent: "intlbreakiterator",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "rules",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "compiled",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getbinaryrules",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getrules",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getrulestatus",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getrulestatusvec",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "intltimezone",
        parent: "",
        methods: &[
            (
                "countequivalentids",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "timezoneId",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "createdefault",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "createenumeration",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "countryOrRawOffset",
                        r#type: "",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.5' => 'string|int|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "createtimezone",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "timezoneId",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "createtimezoneidenumeration",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "type",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "region",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "rawOffset",
                            r#type: "?int",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "fromdatetimezone",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "timezone",
                        r#type: "\\DateTimeZone",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'DateTimeZone'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getcanonicalid",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "timezoneId",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "isSystemId",
                            r#type: "",
                            default: "null",
                            by_reference: true,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "getdisplayname",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "dst",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "style",
                            r#type: "int",
                            default: "2",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "locale",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getdstsavings",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getequivalentid",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "timezoneId",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "offset",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "geterrorcode",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "geterrormessage",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getgmt",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getianaid",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "timezoneId",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "getid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getidforwindowsid",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "timezoneId",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "region",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "getoffset",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "timestamp",
                            r#type: "float",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'float'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "local",
                            r#type: "bool",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "rawOffset",
                            r#type: "",
                            default: "",
                            by_reference: true,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "dstOffset",
                            r#type: "",
                            default: "",
                            by_reference: true,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "getrawoffset",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getregion",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "timezoneId",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "gettzdataversion",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getunknown",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getwindowsid",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "timezoneId",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "hassamerules",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "other",
                        r#type: "\\IntlTimeZone",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "todatetimezone",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "usedaylighttime",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "invalidargumentexception",
        parent: "logicexception",
        methods: &[],
    },
    Class {
        name: "iteratoriterator",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "iterator",
                            r#type: "\\Traversable",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "class",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "current",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getinneriterator",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "key",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "rewind",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "valid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "jsonexception",
        parent: "exception",
        methods: &[],
    },
    Class {
        name: "jsonincrementalparser",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "depth",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "options",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "get",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "options",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "geterror",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "parse",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "json",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "parsefile",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "filename",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "reset",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "lengthexception",
        parent: "logicexception",
        methods: &[],
    },
    Class {
        name: "limititerator",
        parent: "iteratoriterator",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "iterator",
                            r#type: "\\Iterator",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "offset",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "limit",
                            r#type: "int",
                            default: "-1",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "current",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getinneriterator",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getposition",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "key",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "rewind",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "seek",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "offset",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "valid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "locale",
        parent: "",
        methods: &[
            (
                "acceptfromhttp",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "header",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "canonicalize",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "locale",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "composelocale",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "subtags",
                        r#type: "array",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "filtermatches",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "languageTag",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "locale",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "canonicalize",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.0')]",
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getallvariants",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "locale",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getdefault",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getdisplaylanguage",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "locale",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "displayLocale",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.0')]",
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getdisplayname",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "locale",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "displayLocale",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.0')]",
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getdisplayregion",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "locale",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "displayLocale",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.0')]",
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getdisplayscript",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "locale",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "displayLocale",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.0')]",
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getdisplayvariant",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "locale",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "displayLocale",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.0')]",
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getkeywords",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "locale",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getprimarylanguage",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "locale",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getregion",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "locale",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getscript",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "locale",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "lookup",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "languageTag",
                            r#type: "array",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "locale",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "canonicalize",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.0')]",
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "defaultLocale",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.0')]",
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "parselocale",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "locale",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setdefault",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "locale",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "logicexception",
        parent: "exception",
        methods: &[],
    },
    Class {
        name: "messageformatter",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "locale",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "pattern",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "create",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "locale",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "pattern",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "format",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "values",
                        r#type: "array",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "formatmessage",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "locale",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "pattern",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "values",
                            r#type: "array",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "geterrorcode",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "geterrormessage",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getlocale",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getpattern",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "parse",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "string",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "parsemessage",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "locale",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "pattern",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "message",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "setpattern",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "pattern",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "multipleiterator",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "flags",
                        r#type: "int",
                        default: "\\MultipleIterator::MIT_NEED_ALL | \\MultipleIterator::MIT_KEYS_NUMERIC",
                        by_reference: false,
                        variadic: false,
                        attributes: &["#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]"],
                    }],
                },
            ),
            (
                "__debuginfo",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "attachiterator",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "iterator",
                            r#type: "\\Iterator",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "info",
                            r#type: "int|string|null",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "containsiterator",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "iterator",
                        r#type: "\\Iterator",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "countiterators",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "current",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "detachiterator",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "iterator",
                        r#type: "\\Iterator",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "getflags",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "key",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "rewind",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "setflags",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "flags",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "valid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "mysqli",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "hostname",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "username",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "password",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "database",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "port",
                            r#type: "?int",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "socket",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "autocommit",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "enable",
                        r#type: "bool",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "begin_transaction",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "name",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "change_user",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "username",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "password",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "database",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "character_set_name",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "close",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "commit",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "name",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "connect",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "hostname",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "username",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "password",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "database",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "port",
                            r#type: "?int",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "socket",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "debug",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "options",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "dump_debug_info",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "escape_string",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "string",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "execute_query",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "query",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "params",
                            r#type: "?array",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "get_charset",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "get_client_info",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "get_connection_stats",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "get_server_info",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "get_warnings",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "init",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "kill",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "process_id",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "more_results",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "multi_query",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "query",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "next_result",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "options",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "option",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "ping",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "poll",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "read",
                            r#type: "?array",
                            default: "",
                            by_reference: true,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['7.1' => 'array|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "error",
                            r#type: "?array",
                            default: "",
                            by_reference: true,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['7.1' => 'array|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "reject",
                            r#type: "array",
                            default: "",
                            by_reference: true,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'array'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "seconds",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "microseconds",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "prepare",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "query",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "query",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "query",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "result_mode",
                            r#type: "int",
                            default: "\\MYSQLI_STORE_RESULT",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.1')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "real_connect",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "hostname",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "username",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "password",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "database",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "port",
                            r#type: "?int",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "socket",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "real_escape_string",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "string",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "real_query",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "query",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "reap_async_query",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "refresh",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "flags",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "release_savepoint",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "rollback",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "name",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "savepoint",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "select_db",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "database",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "set_charset",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "charset",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "set_opt",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "option",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "ssl_set",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "key",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "certificate",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "ca_certificate",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "ca_path",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "cipher_algos",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "stat",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "stmt_init",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "store_result",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "mode",
                        r#type: "int",
                        default: "0",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Deprecated(since: '8.4')]",
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "thread_safe",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "use_result",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "mysqli_result",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "mysql",
                            r#type: "\\mysqli",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]",
                            ],
                        },
                        Parameter {
                            name: "result_mode",
                            r#type: "int",
                            default: "\\MYSQLI_STORE_RESULT",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "close",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "data_seek",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "offset",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "fetch_all",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "mode",
                        r#type: "int",
                        default: "\\MYSQLI_NUM",
                        by_reference: false,
                        variadic: false,
                        attributes: &["#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.0')]"],
                    }],
                },
            ),
            (
                "fetch_array",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "mode",
                        r#type: "int",
                        default: "\\MYSQLI_BOTH",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "fetch_assoc",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "fetch_column",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "column",
                        r#type: "int",
                        default: "0",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "fetch_field",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "fetch_field_direct",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "index",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "fetch_fields",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "fetch_object",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "class",
                            r#type: "string",
                            default: "'stdClass'",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "constructor_args",
                            r#type: "array",
                            default: "[]",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "fetch_row",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "field_seek",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "index",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "free",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "free_result",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getiterator",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "mysqli_stmt",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "mysql",
                            r#type: "\\mysqli",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mysqli'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "query",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "attr_get",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "attribute",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "attr_set",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "attribute",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "bind_param",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "types",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "var1",
                            r#type: "mixed",
                            default: "",
                            by_reference: true,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "_",
                            r#type: "mixed",
                            default: "",
                            by_reference: true,
                            variadic: true,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "bind_result",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "var1",
                            r#type: "mixed",
                            default: "",
                            by_reference: true,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "_",
                            r#type: "mixed",
                            default: "",
                            by_reference: true,
                            variadic: true,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "close",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "data_seek",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "offset",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "execute",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "params",
                        r#type: "?array",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &["#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable('8.1')]"],
                    }],
                },
            ),
            (
                "fetch",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "free_result",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "get_result",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "get_warnings",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "more_results",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next_result",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "num_rows",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "prepare",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "query",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "reset",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "result_metadata",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "send_long_data",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "param_num",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "data",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "store_result",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "norewinditerator",
        parent: "iteratoriterator",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "iterator",
                        r#type: "\\Iterator",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "current",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getinneriterator",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "key",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "rewind",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "valid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "normalizer",
        parent: "",
        methods: &[
            (
                "getrawdecomposition",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "string",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "form",
                            r#type: "int",
                            default: "16",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "isnormalized",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "string",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "form",
                            r#type: "int",
                            default: "\\Normalizer::FORM_C",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.0')]",
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "normalize",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "string",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "form",
                            r#type: "int",
                            default: "\\Normalizer::FORM_C",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.0')]",
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
        ],
    },
    Class {
        name: "numberformatter",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "locale",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "style",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                                "#[\\JetBrains\\PhpStorm\\ExpectedValues([\\NumberFormatter::DECIMAL, \\NumberFormatter::PATTERN_DECIMAL, \\NumberFormatter::DECIMAL, \\NumberFormatter::CURRENCY, \\NumberFormatter::PERCENT, \\NumberFormatter::SCIENTIFIC, \\NumberFormatter::SPELLOUT, \\NumberFormatter::ORDINAL, \\NumberFormatter::DURATION, \\NumberFormatter::PATTERN_RULEBASED, \\NumberFormatter::CURRENCY_ACCOUNTING, \\NumberFormatter::DEFAULT_STYLE, \\NumberFormatter::IGNORE])]",
                            ],
                        },
                        Parameter {
                            name: "pattern",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "create",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "locale",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "style",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                                "#[\\JetBrains\\PhpStorm\\ExpectedValues([\\NumberFormatter::DECIMAL, \\NumberFormatter::PATTERN_DECIMAL, \\NumberFormatter::DECIMAL, \\NumberFormatter::CURRENCY, \\NumberFormatter::PERCENT, \\NumberFormatter::SCIENTIFIC, \\NumberFormatter::SPELLOUT, \\NumberFormatter::ORDINAL, \\NumberFormatter::DURATION, \\NumberFormatter::PATTERN_RULEBASED, \\NumberFormatter::CURRENCY_ACCOUNTING, \\NumberFormatter::DEFAULT_STYLE, \\NumberFormatter::IGNORE])]",
                            ],
                        },
                        Parameter {
                            name: "pattern",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "format",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "num",
                            r#type: "int|float",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|float'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "type",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "formatcurrency",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "amount",
                            r#type: "float",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'float'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "currency",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getattribute",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "attribute",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "geterrorcode",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "geterrormessage",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getlocale",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "type",
                        r#type: "int",
                        default: "0",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            "#[\\JetBrains\\PhpStorm\\ExpectedValues([\\Locale::VALID_LOCALE, \\Locale::ACTUAL_LOCALE])]",
                        ],
                    }],
                },
            ),
            (
                "getpattern",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getsymbol",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "symbol",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "gettextattribute",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "attribute",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "parse",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "string",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "type",
                            r#type: "int",
                            default: "\\NumberFormatter::TYPE_DOUBLE",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "offset",
                            r#type: "",
                            default: "null",
                            by_reference: true,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "parsecurrency",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "string",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "currency",
                            r#type: "",
                            default: "",
                            by_reference: true,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "offset",
                            r#type: "",
                            default: "null",
                            by_reference: true,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "setattribute",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "attribute",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "int|float",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|float'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "setpattern",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "pattern",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setsymbol",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "symbol",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "settextattribute",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "attribute",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
        ],
    },
    Class {
        name: "outofboundsexception",
        parent: "runtimeexception",
        methods: &[],
    },
    Class {
        name: "outofrangeexception",
        parent: "logicexception",
        methods: &[],
    },
    Class {
        name: "overflowexception",
        parent: "runtimeexception",
        methods: &[],
    },
    Class {
        name: "parentiterator",
        parent: "recursivefilteriterator",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "iterator",
                        r#type: "\\RecursiveIterator",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "accept",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getchildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "haschildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "parseerror",
        parent: "compileerror",
        methods: &[],
    },
    Class {
        name: "pdo",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "dsn",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "username",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "password",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "options",
                            r#type: "?array",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'array|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "__sleep",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__wakeup",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "begintransaction",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "commit",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "connect",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "dsn",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "username",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "password",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "options",
                            r#type: "?array",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "errorcode",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "errorinfo",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "exec",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "statement",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getattribute",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "attribute",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getavailabledrivers",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "intransaction",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "lastinsertid",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "?string",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "pgsqlcopyfromarray",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "tableName",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "rows",
                            r#type: "array",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "separator",
                            r#type: "",
                            default: "\"\\t\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "nullAs",
                            r#type: "",
                            default: "\"\\\\\\\\N\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "fields",
                            r#type: "",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "pgsqlcopyfromfile",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "tableName",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "filename",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "separator",
                            r#type: "",
                            default: "\"\\t\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "nullAs",
                            r#type: "",
                            default: "\"\\\\\\\\N\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "fields",
                            r#type: "",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "pgsqlcopytoarray",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "tableName",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "separator",
                            r#type: "",
                            default: "\"\\t\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "nullAs",
                            r#type: "",
                            default: "\"\\\\\\\\N\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "fields",
                            r#type: "",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "pgsqlcopytofile",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "tableName",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "filename",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "separator",
                            r#type: "",
                            default: "\"\\t\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "nullAs",
                            r#type: "",
                            default: "\"\\\\\\\\N\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "fields",
                            r#type: "",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "pgsqlgetnotify",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "fetchMode",
                            r#type: "",
                            default: "\\PDO::FETCH_DEFAULT",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "timeoutMilliseconds",
                            r#type: "",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "pgsqlgetpid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "pgsqllobcreate",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "pgsqllobopen",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "oid",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "mode",
                            r#type: "",
                            default: "\"rb\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "pgsqllobunlink",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "oid",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "prepare",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "query",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "options",
                            r#type: "array",
                            default: "[]",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'array'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "query",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "query",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "fetchMode",
                            r#type: "?int",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "fetchModeArgs",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: true,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "quote",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "string",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "type",
                            r#type: "int",
                            default: "\\PDO::PARAM_STR",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "rollback",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "setattribute",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "attribute",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "sqlitecreateaggregate",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "function_name",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "step_func",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "finalize_func",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "num_args",
                            r#type: "",
                            default: "-1",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "sqlitecreatecollation",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "callback",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "sqlitecreatefunction",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "function_name",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "callback",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "num_args",
                            r#type: "",
                            default: "-1",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
        ],
    },
    Class {
        name: "pdo\\dblib",
        parent: "pdo",
        methods: &[],
    },
    Class {
        name: "pdo\\firebird",
        parent: "pdo",
        methods: &[(
            "getapiversion",
            Method {
                visibility: "public",
                params: &[],
            },
        )],
    },
    Class {
        name: "pdo\\mysql",
        parent: "pdo",
        methods: &[(
            "getwarningcount",
            Method {
                visibility: "public",
                params: &[],
            },
        )],
    },
    Class {
        name: "pdo\\odbc",
        parent: "pdo",
        methods: &[],
    },
    Class {
        name: "pdo\\pgsql",
        parent: "pdo",
        methods: &[
            (
                "copyfromarray",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "tableName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "rows",
                            r#type: "array",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "separator",
                            r#type: "string",
                            default: "\"\\t\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "nullAs",
                            r#type: "string",
                            default: "\"\\\\\\\\N\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "fields",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "copyfromfile",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "tableName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "filename",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "separator",
                            r#type: "string",
                            default: "\"\\t\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "nullAs",
                            r#type: "string",
                            default: "\"\\\\\\\\N\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "fields",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "copytoarray",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "tableName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "separator",
                            r#type: "string",
                            default: "\"\\t\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "nullAs",
                            r#type: "string",
                            default: "\"\\\\\\\\N\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "fields",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "copytofile",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "tableName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "filename",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "separator",
                            r#type: "string",
                            default: "\"\\t\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "nullAs",
                            r#type: "string",
                            default: "\"\\\\\\\\N\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "fields",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "escapeidentifier",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "input",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "getnotify",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "fetchMode",
                            r#type: "int",
                            default: "\\PDO::FETCH_DEFAULT",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "timeoutMilliseconds",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "getpid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "lobcreate",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "lobopen",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "oid",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "mode",
                            r#type: "string",
                            default: "\"rb\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "lobunlink",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "oid",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "setnoticecallback",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "callback",
                        r#type: "?callable",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "pdo\\sqlite",
        parent: "pdo",
        methods: &[
            (
                "createaggregate",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "step",
                            r#type: "callable",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "finalize",
                            r#type: "callable",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "numArgs",
                            r#type: "int",
                            default: "-1",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "createcollation",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "callback",
                            r#type: "callable",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "createfunction",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "function_name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "callback",
                            r#type: "callable",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "num_args",
                            r#type: "int",
                            default: "-1",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "loadextension",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "openblob",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "table",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "column",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "rowid",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "dbname",
                            r#type: "?string",
                            default: "\"main\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "\\Pdo\\Sqlite::OPEN_READONLY",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
        ],
    },
    Class {
        name: "pdoexception",
        parent: "runtimeexception",
        methods: &[],
    },
    Class {
        name: "pdostatement",
        parent: "",
        methods: &[
            (
                "__sleep",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__wakeup",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "bindcolumn",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "column",
                            r#type: "int|string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "var",
                            r#type: "mixed",
                            default: "",
                            by_reference: true,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "type",
                            r#type: "int",
                            default: "\\PDO::PARAM_STR",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "maxLength",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "driverOptions",
                            r#type: "mixed",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "bindparam",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "param",
                            r#type: "int|string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "var",
                            r#type: "mixed",
                            default: "",
                            by_reference: true,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "type",
                            r#type: "int",
                            default: "\\PDO::PARAM_STR",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "maxLength",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "driverOptions",
                            r#type: "mixed",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "bindvalue",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "param",
                            r#type: "int|string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "type",
                            r#type: "int",
                            default: "\\PDO::PARAM_STR",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "closecursor",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "columncount",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "connect",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "debugdumpparams",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "errorcode",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "errorinfo",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "execute",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "params",
                        r#type: "?array",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'array|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "fetch",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "mode",
                            r#type: "int",
                            default: "\\PDO::FETCH_DEFAULT",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "cursorOrientation",
                            r#type: "int",
                            default: "\\PDO::FETCH_ORI_NEXT",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "cursorOffset",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "fetchall",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "mode",
                            r#type: "int",
                            default: "\\PDO::FETCH_DEFAULT",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "args",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: true,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "fetchcolumn",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "column",
                        r#type: "int",
                        default: "0",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "fetchobject",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "class",
                            r#type: "?string",
                            default: "\"stdClass\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "constructorArgs",
                            r#type: "array",
                            default: "[]",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'array'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getattribute",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getcolumnmeta",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "column",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getiterator",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "nextrowset",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "rowcount",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "setattribute",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "attribute",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "setfetchmode",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "mode",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "args",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: true,
                            attributes: &[],
                        },
                    ],
                },
            ),
        ],
    },
    Class {
        name: "php_user_filter",
        parent: "",
        methods: &[
            (
                "filter",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "in",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "out",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "consumed",
                            r#type: "",
                            default: "",
                            by_reference: true,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "closing",
                            r#type: "bool",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "onclose",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "oncreate",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "random\\brokenrandomengineerror",
        parent: "random\\randomerror",
        methods: &[],
    },
    Class {
        name: "random\\randomerror",
        parent: "error",
        methods: &[],
    },
    Class {
        name: "random\\randomexception",
        parent: "exception",
        methods: &[],
    },
    Class {
        name: "rangeexception",
        parent: "runtimeexception",
        methods: &[],
    },
    Class {
        name: "recursivearrayiterator",
        parent: "arrayiterator",
        methods: &[
            (
                "getchildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "haschildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "key",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "recursivecachingiterator",
        parent: "cachingiterator",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "iterator",
                            r#type: "\\Iterator",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "\\CachingIterator::CALL_TOSTRING",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getchildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "haschildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "recursivecallbackfilteriterator",
        parent: "callbackfilteriterator",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "iterator",
                            r#type: "\\RecursiveIterator",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "callback",
                            r#type: "callable",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'callable'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getchildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "haschildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "recursivedirectoryiterator",
        parent: "filesystemiterator",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "directory",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "\\FilesystemIterator::KEY_AS_PATHNAME | \\FilesystemIterator::CURRENT_AS_FILEINFO",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "current",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getchildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getsubpath",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getsubpathname",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "haschildren",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "allowLinks",
                        r#type: "bool",
                        default: "false",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "key",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "rewind",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "recursivefilteriterator",
        parent: "filteriterator",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "iterator",
                        r#type: "\\RecursiveIterator",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "getchildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "haschildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "recursiveiteratoriterator",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "iterator",
                            r#type: "\\Traversable",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "mode",
                            r#type: "int",
                            default: "self::LEAVES_ONLY",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "beginchildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "beginiteration",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "callgetchildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "callhaschildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "current",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "endchildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "enditeration",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getdepth",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getinneriterator",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getmaxdepth",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getsubiterator",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "level",
                        r#type: "?int",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "key",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "nextelement",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "rewind",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "setmaxdepth",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "maxDepth",
                        r#type: "int",
                        default: "-1",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "valid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "recursiveregexiterator",
        parent: "regexiterator",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "iterator",
                            r#type: "\\RecursiveIterator",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "pattern",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "mode",
                            r#type: "int",
                            default: "\\RegexIterator::MATCH",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "pregFlags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getchildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "haschildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "recursivetreeiterator",
        parent: "recursiveiteratoriterator",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "iterator",
                            r#type: "\\Traversable",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.5' => 'RecursiveIterator|IteratorAggregate', '7.1' => 'Traversable'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "self::BYPASS_KEY",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "cachingIteratorFlags",
                            r#type: "int",
                            default: "\\CachingIterator::CATCH_GET_CHILD",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "mode",
                            r#type: "int",
                            default: "\\RecursiveIteratorIterator::SELF_FIRST",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "beginchildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "beginiteration",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "callgetchildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "callhaschildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "current",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "endchildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "enditeration",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getentry",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getpostfix",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getprefix",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "key",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "nextelement",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "rewind",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "setpostfix",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "postfix",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &["#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.3')]"],
                    }],
                },
            ),
            (
                "setprefixpart",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "part",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "valid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "reflection",
        parent: "",
        methods: &[(
            "getmodifiernames",
            Method {
                visibility: "public",
                params: &[Parameter {
                    name: "modifiers",
                    r#type: "int",
                    default: "",
                    by_reference: false,
                    variadic: false,
                    attributes: &[
                        "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                    ],
                }],
            },
        )],
    },
    Class {
        name: "reflectionattribute",
        parent: "",
        methods: &[
            (
                "__tostring",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getarguments",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getname",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "gettarget",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isrepeated",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "newinstance",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "reflectionclass",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "objectOrClass",
                        r#type: "object|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'object|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "__tostring",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getattributes",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "getconstant",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getconstants",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "filter",
                        r#type: "?int",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &["#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]"],
                    }],
                },
            ),
            (
                "getconstructor",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getdefaultproperties",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getdoccomment",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getendline",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getextension",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getextensionname",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getfilename",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getinterfacenames",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getinterfaces",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getlazyinitializer",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "object",
                        r#type: "object",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "getmethod",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getmethods",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "filter",
                        r#type: "?int",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getmodifiers",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getname",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getnamespacename",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getparentclass",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getproperties",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "filter",
                        r#type: "?int",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getproperty",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getreflectionconstant",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "getreflectionconstants",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "filter",
                        r#type: "?int",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &["#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]"],
                    }],
                },
            ),
            (
                "getshortname",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getstartline",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getstaticproperties",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getstaticpropertyvalue",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "default",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "gettraitaliases",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "gettraitnames",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "gettraits",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "hasconstant",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "hasmethod",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "hasproperty",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "implementsinterface",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "interface",
                        r#type: "\\ReflectionClass|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'ReflectionClass|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "initializelazyobject",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "object",
                        r#type: "object",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "innamespace",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isabstract",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isanonymous",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "iscloneable",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isenum",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isfinal",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isinstance",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "object",
                        r#type: "object",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'object'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "isinstantiable",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isinterface",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isinternal",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isiterable",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isiterateable",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isreadonly",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "issubclassof",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "class",
                        r#type: "\\ReflectionClass|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'ReflectionClass|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "istrait",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isuninitializedlazyobject",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "object",
                        r#type: "object",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "isuserdefined",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "marklazyobjectasinitialized",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "object",
                        r#type: "object",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "newinstance",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "args",
                        r#type: "mixed",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[],
                    }],
                },
            ),
            (
                "newinstanceargs",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "args",
                        r#type: "array",
                        default: "[]",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "newinstancewithoutconstructor",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "newlazyghost",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "initializer",
                            r#type: "callable",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "options",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "newlazyproxy",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "factory",
                            r#type: "callable",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "options",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "resetaslazyghost",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "object",
                            r#type: "object",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "initializer",
                            r#type: "callable",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "options",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "resetaslazyproxy",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "object",
                            r#type: "object",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "factory",
                            r#type: "callable",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "options",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "setstaticpropertyvalue",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
        ],
    },
    Class {
        name: "reflectionclassconstant",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "class",
                            r#type: "string|object",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|object'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "constant",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "__tostring",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getattributes",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "getdeclaringclass",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getdoccomment",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getmodifiers",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getname",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "gettype",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getvalue",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "hastype",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isdeprecated",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isenumcase",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isfinal",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isprivate",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isprotected",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "ispublic",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "reflectionconstant",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "__tostring",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getname",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getnamespacename",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getshortname",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getvalue",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isdeprecated",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "reflectionenum",
        parent: "reflectionclass",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "objectOrClass",
                        r#type: "object|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "getbackingtype",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getcase",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "getcases",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "hascase",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "isbacked",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "reflectionenumbackedcase",
        parent: "reflectionenumunitcase",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "class",
                            r#type: "object|string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "constant",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "getbackingvalue",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "reflectionenumunitcase",
        parent: "reflectionclassconstant",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "class",
                            r#type: "object|string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "constant",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "getenum",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getvalue",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "reflectionexception",
        parent: "exception",
        methods: &[],
    },
    Class {
        name: "reflectionextension",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "__tostring",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getclasses",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getclassnames",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getconstants",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getdependencies",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getfunctions",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getinientries",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getname",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getversion",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "info",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "ispersistent",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "istemporary",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "reflectionfunction",
        parent: "reflectionfunctionabstract",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "function",
                        r#type: "\\Closure|string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'Closure|string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "__tostring",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getclosure",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "invoke",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "args",
                        r#type: "mixed",
                        default: "",
                        by_reference: false,
                        variadic: true,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "invokeargs",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "args",
                        r#type: "array",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "isanonymous",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isdisabled",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "reflectionfunctionabstract",
        parent: "",
        methods: &[
            (
                "__tostring",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getattributes",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "getclosurecalledclass",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getclosurescopeclass",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getclosurethis",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getclosureusedvariables",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getdoccomment",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getendline",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getextension",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getextensionname",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getfilename",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getname",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getnamespacename",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getnumberofparameters",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getnumberofrequiredparameters",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getparameters",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getreturntype",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getshortname",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getstartline",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getstaticvariables",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "gettentativereturntype",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "hasreturntype",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "hastentativereturntype",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "innamespace",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isclosure",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isdeprecated",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isgenerator",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isinternal",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isstatic",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isuserdefined",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isvariadic",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "returnsreference",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "reflectionintersectiontype",
        parent: "reflectiontype",
        methods: &[(
            "gettypes",
            Method {
                visibility: "public",
                params: &[],
            },
        )],
    },
    Class {
        name: "reflectionmethod",
        parent: "reflectionfunctionabstract",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "objectOrMethod",
                            r#type: "object|string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'object|string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "method",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "__tostring",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "createfrommethodname",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "method",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "getclosure",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "object",
                        r#type: "?object",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.4')]",
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'object|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getdeclaringclass",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getmodifiers",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getprototype",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "hasprototype",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "invoke",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "object",
                            r#type: "?object",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'object|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "args",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: true,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "invokeargs",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "object",
                            r#type: "?object",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'object|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "args",
                            r#type: "array",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "isabstract",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isconstructor",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isdestructor",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isfinal",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isprivate",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isprotected",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "ispublic",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isstatic",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "setaccessible",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "accessible",
                        r#type: "bool",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "reflectionnamedtype",
        parent: "reflectiontype",
        methods: &[
            (
                "getname",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isbuiltin",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "reflectionobject",
        parent: "reflectionclass",
        methods: &[(
            "__construct",
            Method {
                visibility: "public",
                params: &[Parameter {
                    name: "object",
                    r#type: "object",
                    default: "",
                    by_reference: false,
                    variadic: false,
                    attributes: &[
                        "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'object'], default: '')]",
                    ],
                }],
            },
        )],
    },
    Class {
        name: "reflectionparameter",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "function",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "param",
                            r#type: "string|int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "__tostring",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "allowsnull",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "canbepassedbyvalue",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getattributes",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "getclass",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getdeclaringclass",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getdeclaringfunction",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getdefaultvalue",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getdefaultvalueconstantname",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getname",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getposition",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "gettype",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "hastype",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isarray",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "iscallable",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isdefaultvalueavailable",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isdefaultvalueconstant",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isoptional",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "ispassedbyreference",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "ispromoted",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isvariadic",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "reflectionproperty",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "class",
                            r#type: "object|string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'object|string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "property",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "__tostring",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getattributes",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "getdeclaringclass",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getdefaultvalue",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getdoccomment",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "gethook",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "type",
                        r#type: "\\PropertyHookType",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "gethooks",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getmodifiers",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getname",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getrawvalue",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "object",
                        r#type: "object",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "getsettabletype",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "gettype",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getvalue",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "object",
                        r#type: "?object",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'object|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "hasdefaultvalue",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "hashook",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "type",
                        r#type: "\\PropertyHookType",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "hashooks",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "hastype",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isabstract",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isdefault",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isdynamic",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isfinal",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isinitialized",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "object",
                        r#type: "?object",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "islazy",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "object",
                        r#type: "object",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "isprivate",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isprivateset",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "ispromoted",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isprotected",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isprotectedset",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "ispublic",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isreadonly",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isstatic",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isvirtual",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "setaccessible",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "accessible",
                        r#type: "bool",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "setrawvalue",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "object",
                            r#type: "object",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "value",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "setrawvaluewithoutlazyinitialization",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "object",
                            r#type: "object",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "value",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "setvalue",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "objectOrValue",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "skiplazyinitialization",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "object",
                        r#type: "object",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "reflectiontype",
        parent: "",
        methods: &[
            (
                "__tostring",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "allowsnull",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "reflectionuniontype",
        parent: "reflectiontype",
        methods: &[(
            "gettypes",
            Method {
                visibility: "public",
                params: &[],
            },
        )],
    },
    Class {
        name: "reflectionzendextension",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "__tostring",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getauthor",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getcopyright",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getname",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "geturl",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getversion",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "regexiterator",
        parent: "filteriterator",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "iterator",
                            r#type: "\\Iterator",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "pattern",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "mode",
                            r#type: "int",
                            default: "self::MATCH",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "pregFlags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "accept",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getflags",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getmode",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getpregflags",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getregex",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "setflags",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "flags",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setmode",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "mode",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setpregflags",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "pregFlags",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "requestparsebodyexception",
        parent: "exception",
        methods: &[],
    },
    Class {
        name: "resourcebundle",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "locale",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "bundle",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "fallback",
                            r#type: "bool",
                            default: "true",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "count",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "create",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "locale",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "bundle",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "fallback",
                            r#type: "bool",
                            default: "true",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "get",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "index",
                            r#type: "string|int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.4' => 'string|int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "fallback",
                            r#type: "bool",
                            default: "true",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "geterrorcode",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "geterrormessage",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getiterator",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getlocales",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "bundle",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "runtimeexception",
        parent: "exception",
        methods: &[],
    },
    Class {
        name: "simplexmlelement",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "data",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "options",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "dataIsURL",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "namespaceOrPrefix",
                            r#type: "string",
                            default: "\"\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "isPrefix",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "__debuginfo",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__tostring",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "addattribute",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "qualifiedName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]",
                            ],
                        },
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "addchild",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "qualifiedName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "asxml",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "filename",
                        r#type: "?string",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "attributes",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespaceOrPrefix",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "isPrefix",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "children",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "namespaceOrPrefix",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "isPrefix",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "count",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "current",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getchildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getdocnamespaces",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "recursive",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "fromRoot",
                            r#type: "bool",
                            default: "true",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getname",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getnamespaces",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "recursive",
                        r#type: "bool",
                        default: "false",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "haschildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "key",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "offsetexists",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "offset",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "offsetget",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "offset",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "offsetset",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "offset",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "value",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "offsetunset",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "offset",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "registerxpathnamespace",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "prefix",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "namespace",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "rewind",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "savexml",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "filename",
                        r#type: "?string",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "valid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "xpath",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "expression",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "simplexmliterator",
        parent: "simplexmlelement",
        methods: &[
            (
                "__tostring",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "count",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "current",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getchildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "haschildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "key",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "rewind",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "valid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "spldoublylinkedlist",
        parent: "",
        methods: &[
            (
                "__debuginfo",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__serialize",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__unserialize",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "array",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "add",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "index",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "bottom",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "count",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "current",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getiteratormode",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isempty",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "key",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "offsetexists",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "index",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "offsetget",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "index",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "offsetset",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "index",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "value",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "offsetunset",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "index",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "pop",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "prev",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "push",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "value",
                        r#type: "mixed",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "rewind",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "serialize",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "setiteratormode",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "mode",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "shift",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "top",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "unserialize",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "unshift",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "value",
                        r#type: "mixed",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "valid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "splfileinfo",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "filename",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "__debuginfo",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__tostring",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__wakeup",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "_bad_state_ex",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getatime",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getbasename",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "suffix",
                        r#type: "string",
                        default: "''",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getctime",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getextension",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getfileinfo",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "class",
                        r#type: "?string",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getfilename",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getgroup",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getinode",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getlinktarget",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getmtime",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getowner",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getpath",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getpathinfo",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "class",
                        r#type: "?string",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getpathname",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getperms",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getrealpath",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getsize",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "gettype",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isdir",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isexecutable",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isfile",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "islink",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isreadable",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "iswritable",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "openfile",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "mode",
                            r#type: "string",
                            default: "'r'",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "useIncludePath",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "context",
                            r#type: "",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "setfileclass",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "class",
                        r#type: "string",
                        default: "\\SplFileObject::class",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setinfoclass",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "class",
                        r#type: "string",
                        default: "\\SplFileInfo::class",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "splfileobject",
        parent: "splfileinfo",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "filename",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "mode",
                            r#type: "string",
                            default: "'r'",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "useIncludePath",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "context",
                            r#type: "",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "__tostring",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "current",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "eof",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "fflush",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "fgetc",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "fgetcsv",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "separator",
                            r#type: "string",
                            default: "\",\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "enclosure",
                            r#type: "string",
                            default: "\"\\\"\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "escape",
                            r#type: "string",
                            default: "\"\\\\\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "fgets",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "flock",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "operation",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "wouldBlock",
                            r#type: "",
                            default: "null",
                            by_reference: true,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "fpassthru",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "fputcsv",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "fields",
                            r#type: "array",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "separator",
                            r#type: "string",
                            default: "','",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "enclosure",
                            r#type: "string",
                            default: "'\"'",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "escape",
                            r#type: "string",
                            default: "\"\\\\\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "eol",
                            r#type: "string",
                            default: "\\PHP_EOL",
                            by_reference: false,
                            variadic: false,
                            attributes: &["#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable('8.1')]"],
                        },
                    ],
                },
            ),
            (
                "fread",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "length",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "fscanf",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "format",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "vars",
                            r#type: "mixed",
                            default: "",
                            by_reference: true,
                            variadic: true,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "fseek",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "offset",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "whence",
                            r#type: "int",
                            default: "\\SEEK_SET",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "fstat",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "ftell",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "ftruncate",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "size",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "fwrite",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "data",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "length",
                            r#type: "int",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int', '8.5' => 'int|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getchildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getcsvcontrol",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getcurrentline",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getflags",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getmaxlinelen",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "haschildren",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "key",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "rewind",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "seek",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "line",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setcsvcontrol",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "separator",
                            r#type: "string",
                            default: "\",\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "enclosure",
                            r#type: "string",
                            default: "\"\\\"\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "escape",
                            r#type: "string",
                            default: "\"\\\\\"",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "setflags",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "flags",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setmaxlinelen",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "maxLength",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "valid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "splfixedarray",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "size",
                        r#type: "int",
                        default: "0",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "__serialize",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__unserialize",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "array",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "__wakeup",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "count",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "fromarray",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "array",
                            r#type: "array",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'array'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "preserveKeys",
                            r#type: "bool",
                            default: "true",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getiterator",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getsize",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "jsonserialize",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "offsetexists",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "index",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "offsetget",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "index",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "offsetset",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "index",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "value",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "offsetunset",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "index",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "setsize",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "size",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "toarray",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "splheap",
        parent: "",
        methods: &[
            (
                "__debuginfo",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "compare",
                Method {
                    visibility: "protected",
                    params: &[
                        Parameter {
                            name: "value1",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value2",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "count",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "current",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "extract",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "insert",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "value",
                        r#type: "mixed",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "iscorrupted",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isempty",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "key",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "recoverfromcorruption",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "rewind",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "top",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "valid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "splmaxheap",
        parent: "splheap",
        methods: &[(
            "compare",
            Method {
                visibility: "protected",
                params: &[
                    Parameter {
                        name: "value1",
                        r#type: "mixed",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                        ],
                    },
                    Parameter {
                        name: "value2",
                        r#type: "mixed",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                        ],
                    },
                ],
            },
        )],
    },
    Class {
        name: "splminheap",
        parent: "splheap",
        methods: &[
            (
                "compare",
                Method {
                    visibility: "protected",
                    params: &[
                        Parameter {
                            name: "value1",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value2",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "count",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "current",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "extract",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "insert",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "value",
                        r#type: "mixed",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "isempty",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "key",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "recoverfromcorruption",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "rewind",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "top",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "valid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "splobjectstorage",
        parent: "",
        methods: &[
            (
                "__debuginfo",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__serialize",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "__unserialize",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "array",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "addall",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "storage",
                        r#type: "\\SplObjectStorage",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'SplObjectStorage'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "attach",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "object",
                            r#type: "object",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'object'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "info",
                            r#type: "mixed",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "contains",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "object",
                        r#type: "object",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'object'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "count",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "mode",
                        r#type: "int",
                        default: "\\COUNT_NORMAL",
                        by_reference: false,
                        variadic: false,
                        attributes: &["#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]"],
                    }],
                },
            ),
            (
                "current",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "detach",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "object",
                        r#type: "object",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'object'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "gethash",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "object",
                        r#type: "object",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'object'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getinfo",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "key",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "offsetexists",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "object",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "offsetget",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "object",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "offsetset",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "object",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.1' => 'mixed'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "info",
                            r#type: "mixed",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "offsetunset",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "object",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "removeall",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "storage",
                        r#type: "\\SplObjectStorage",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'SplObjectStorage'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "removeallexcept",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "storage",
                        r#type: "\\SplObjectStorage",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'SplObjectStorage'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "rewind",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "seek",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "offset",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "serialize",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "setinfo",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "info",
                        r#type: "mixed",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "unserialize",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "data",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "valid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "splpriorityqueue",
        parent: "",
        methods: &[
            (
                "__debuginfo",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "compare",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "priority1",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "priority2",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "count",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "current",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "extract",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getextractflags",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "insert",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "value",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "priority",
                            r#type: "mixed",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "iscorrupted",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "isempty",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "key",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "recoverfromcorruption",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "rewind",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "setextractflags",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "flags",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "top",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "valid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
        ],
    },
    Class {
        name: "splqueue",
        parent: "spldoublylinkedlist",
        methods: &[
            (
                "dequeue",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "enqueue",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "value",
                        r#type: "mixed",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'mixed'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setiteratormode",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "mode",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "splstack",
        parent: "spldoublylinkedlist",
        methods: &[(
            "setiteratormode",
            Method {
                visibility: "public",
                params: &[Parameter {
                    name: "mode",
                    r#type: "int",
                    default: "",
                    by_reference: false,
                    variadic: false,
                    attributes: &[
                        "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                    ],
                }],
            },
        )],
    },
    Class {
        name: "spltempfileobject",
        parent: "splfileobject",
        methods: &[(
            "__construct",
            Method {
                visibility: "public",
                params: &[Parameter {
                    name: "maxMemory",
                    r#type: "int",
                    default: "2097152",
                    by_reference: false,
                    variadic: false,
                    attributes: &[
                        "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                    ],
                }],
            },
        )],
    },
    Class {
        name: "spoofchecker",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "areconfusable",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "string1",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "string2",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "errorCode",
                            r#type: "",
                            default: "null",
                            by_reference: true,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "issuspicious",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "string",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "errorCode",
                            r#type: "",
                            default: "null",
                            by_reference: true,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "setallowedchars",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "pattern",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "patternOptions",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "setallowedlocales",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "locales",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setchecks",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "checks",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setrestrictionlevel",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "level",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "stdclass",
        parent: "",
        methods: &[],
    },
    Class {
        name: "transliterator",
        parent: "",
        methods: &[
            (
                "create",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "id",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "direction",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                                "#[\\JetBrains\\PhpStorm\\ExpectedValues([\\Transliterator::FORWARD, \\Transliterator::REVERSE])]",
                            ],
                        },
                    ],
                },
            ),
            (
                "createfromrules",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "rules",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "direction",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                                "#[\\JetBrains\\PhpStorm\\ExpectedValues([\\Transliterator::FORWARD, \\Transliterator::REVERSE])]",
                            ],
                        },
                    ],
                },
            ),
            (
                "createinverse",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "geterrorcode",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "geterrormessage",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "listids",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "transliterate",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "string",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "start",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "end",
                            r#type: "int",
                            default: "-1",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
        ],
    },
    Class {
        name: "typeerror",
        parent: "error",
        methods: &[],
    },
    Class {
        name: "uconverter",
        parent: "",
        methods: &[
            (
                "__construct",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "destination_encoding",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "source_encoding",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "convert",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "str",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "reverse",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "fromucallback",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "reason",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "source",
                            r#type: "array",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'array'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "codePoint",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "error",
                            r#type: "",
                            default: "",
                            by_reference: true,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "getaliases",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.0')]",
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getavailable",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getdestinationencoding",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getdestinationtype",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "geterrorcode",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "geterrormessage",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getsourceencoding",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getsourcetype",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getstandards",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getsubstchars",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "reasontext",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "reason",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &["#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]"],
                    }],
                },
            ),
            (
                "setdestinationencoding",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "encoding",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setsourceencoding",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "encoding",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setsubstchars",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "chars",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "toucallback",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "reason",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "source",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "codeUnits",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "error",
                            r#type: "",
                            default: "",
                            by_reference: true,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "transcode",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "str",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "toEncoding",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "fromEncoding",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "options",
                            r#type: "?array",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['7.1' => 'array|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
        ],
    },
    Class {
        name: "underflowexception",
        parent: "runtimeexception",
        methods: &[],
    },
    Class {
        name: "unexpectedvalueexception",
        parent: "runtimeexception",
        methods: &[],
    },
    Class {
        name: "unhandledmatcherror",
        parent: "error",
        methods: &[],
    },
    Class {
        name: "valueerror",
        parent: "error",
        methods: &[],
    },
    Class {
        name: "xmlreader",
        parent: "",
        methods: &[
            (
                "close",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "expand",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "baseNode",
                        r#type: "?\\DOMNode",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.0')]",
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'DOMNode|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "fromstream",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "stream",
                            r#type: "",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "encoding",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "documentUri",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "fromstring",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "source",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "encoding",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "fromuri",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "uri",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "encoding",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "getattribute",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getattributeno",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "index",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getattributens",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "namespace",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getparserproperty",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "property",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "isvalid",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "lookupnamespace",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "prefix",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "movetoattribute",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "movetoattributeno",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "index",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "movetoattributens",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "namespace",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "movetoelement",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "movetofirstattribute",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "movetonextattribute",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "next",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "?string",
                        default: "null",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "open",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "uri",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "encoding",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "read",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "readinnerxml",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "readouterxml",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "readstring",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "setparserproperty",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "property",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "bool",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "setrelaxngschema",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "filename",
                        r#type: "?string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setrelaxngschemasource",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "source",
                        r#type: "?string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setschema",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "filename",
                        r#type: "?string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "xml",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "source",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "encoding",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
        ],
    },
    Class {
        name: "xmlwriter",
        parent: "",
        methods: &[
            (
                "endattribute",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "endcdata",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "endcomment",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "enddocument",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "enddtd",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "enddtdattlist",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "enddtdelement",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "enddtdentity",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "endelement",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "endpi",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "flush",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "empty",
                        r#type: "bool",
                        default: "true",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "fullendelement",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "openmemory",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "openuri",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "uri",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "outputmemory",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "flush",
                        r#type: "bool",
                        default: "true",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setindent",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "enable",
                        r#type: "bool",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setindentstring",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "indentation",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "startattribute",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "startattributens",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "prefix",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "startcdata",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "startcomment",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "startdocument",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "version",
                            r#type: "?string",
                            default: "'1.0'",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "encoding",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "standalone",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "startdtd",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "qualifiedName",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "publicId",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "systemId",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "startdtdattlist",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "startdtdelement",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "qualifiedName",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "startdtdentity",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "isParam",
                            r#type: "bool",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "startelement",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "startelementns",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "prefix",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "startpi",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "target",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "text",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "content",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "tomemory",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "tostream",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "stream",
                        r#type: "",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "touri",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "uri",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[],
                    }],
                },
            ),
            (
                "writeattribute",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "writeattributens",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "prefix",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "writecdata",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "content",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "writecomment",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "content",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "writedtd",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "publicId",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "systemId",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "content",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "writedtdattlist",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "content",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "writedtdelement",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "content",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "writedtdentity",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "content",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "isParam",
                            r#type: "bool",
                            default: "false",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "publicId",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "systemId",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "notationData",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "writeelement",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "content",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "writeelementns",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "prefix",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "namespace",
                            r#type: "?string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "content",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "writepi",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "target",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "content",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "writeraw",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "content",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
        ],
    },
    Class {
        name: "ziparchive",
        parent: "",
        methods: &[
            (
                "addemptydir",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "dirname",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]",
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "addfile",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "filepath",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "entryname",
                            r#type: "string",
                            default: "''",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "start",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "length",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "8192",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]",
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "addfromstring",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "content",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "8192",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '8.0')]",
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "addglob",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "pattern",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "options",
                            r#type: "array",
                            default: "[]",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "addpattern",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "pattern",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "path",
                            r#type: "string",
                            default: "'.'",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "options",
                            r#type: "array",
                            default: "[]",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "clearerror",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "close",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "count",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "deleteindex",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "index",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "deletename",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "extractto",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "pathto",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "files",
                            r#type: "array|string|null",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'array|string|null'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getarchivecomment",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "flags",
                        r#type: "int",
                        default: "0",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getarchiveflag",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "flag",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.3' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.3' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getcommentindex",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "index",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getcommentname",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getexternalattributesindex",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "index",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "opsys",
                            r#type: "int",
                            default: "",
                            by_reference: true,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "attr",
                            r#type: "int",
                            default: "",
                            by_reference: true,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getexternalattributesname",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "opsys",
                            r#type: "int",
                            default: "",
                            by_reference: true,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "attr",
                            r#type: "int",
                            default: "",
                            by_reference: true,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getfromindex",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "index",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "len",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getfromname",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "len",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getnameindex",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "index",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getstatusstring",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "getstream",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "getstreamindex",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "index",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "getstreamname",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.2' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.2' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "iscompressionmethodsupported",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "method",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "enc",
                            r#type: "bool",
                            default: "true",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "isencryptionmethodsupported",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "method",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "enc",
                            r#type: "bool",
                            default: "true",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'bool'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "locatename",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "open",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "filename",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "registercancelcallback",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "callback",
                        r#type: "callable",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'callable'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "registerprogresscallback",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "rate",
                            r#type: "float",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'float'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "callback",
                            r#type: "callable",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'callable'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "renameindex",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "index",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "new_name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "renamename",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "new_name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "replacefile",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "filepath",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "index",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "start",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "length",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "setarchivecomment",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "comment",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "setarchiveflag",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "flag",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.3' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "value",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.3' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "setcommentindex",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "index",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "comment",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "setcommentname",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "comment",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "setcompressionindex",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "index",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "method",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "compflags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "setcompressionname",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "method",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "compflags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "setencryptionindex",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "index",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "method",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "password",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "setencryptionname",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "method",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                        Parameter {
                            name: "password",
                            r#type: "?string",
                            default: "null",
                            by_reference: false,
                            variadic: false,
                            attributes: &[],
                        },
                    ],
                },
            ),
            (
                "setexternalattributesindex",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "index",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "opsys",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "attr",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "setexternalattributesname",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "opsys",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "attr",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "setmtimeindex",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "index",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "timestamp",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "setmtimename",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "timestamp",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "setpassword",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "password",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "statindex",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "index",
                            r#type: "int",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "statname",
                Method {
                    visibility: "public",
                    params: &[
                        Parameter {
                            name: "name",
                            r#type: "string",
                            default: "",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                            ],
                        },
                        Parameter {
                            name: "flags",
                            r#type: "int",
                            default: "0",
                            by_reference: false,
                            variadic: false,
                            attributes: &[
                                "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                            ],
                        },
                    ],
                },
            ),
            (
                "unchangeall",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "unchangearchive",
                Method {
                    visibility: "public",
                    params: &[],
                },
            ),
            (
                "unchangeindex",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "index",
                        r#type: "int",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'int'], default: '')]",
                        ],
                    }],
                },
            ),
            (
                "unchangename",
                Method {
                    visibility: "public",
                    params: &[Parameter {
                        name: "name",
                        r#type: "string",
                        default: "",
                        by_reference: false,
                        variadic: false,
                        attributes: &[
                            "#[\\JetBrains\\PhpStorm\\Internal\\LanguageLevelTypeAware(['8.0' => 'string'], default: '')]",
                        ],
                    }],
                },
            ),
        ],
    },
];
