//! Retypes an autowired JsonStreamWriter or JsonStreamReader, deprecated in Symfony 8.2, to its interface when only
//! write() or read() is called on it. Constructors and controller actions are autowired.

use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::symfony::{NarrowedType, narrow_autowired_parameters};

/// Each deprecated type and the one it narrows to.
const NARROWED: &[(&str, NarrowedType)] = &[
    (
        "Symfony\\Component\\JsonStreamer\\JsonStreamWriter",
        NarrowedType {
            new_type: "Symfony\\Component\\JsonStreamer\\StreamWriterInterface",
            method: "write",
        },
    ),
    (
        "Symfony\\Component\\JsonStreamer\\JsonStreamReader",
        NarrowedType {
            new_type: "Symfony\\Component\\JsonStreamer\\StreamReaderInterface",
            method: "read",
        },
    ),
];

/// Turns `__construct(private JsonStreamWriter $writer)` into
/// `__construct(private \Symfony\Component\JsonStreamer\StreamWriterInterface $writer)`.
#[derive(Default)]
pub struct NarrowJsonStreamerAutowiringType {
    class_registry: Option<Arc<Registry>>,
}

impl NarrowJsonStreamerAutowiringType {
    /// Also finds the controllers whose parent class another file declares.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        NarrowJsonStreamerAutowiringType {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for NarrowJsonStreamerAutowiringType {
    fn name(&self) -> &'static str {
        "narrow-json-streamer-autowiring-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        narrow_autowired_parameters(context, root, NARROWED, self.class_registry.as_deref());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::NarrowJsonStreamerAutowiringType;
    use rustor_base::testing::assert_rule;

    #[test]
    fn narrows_a_writer_and_a_reader_to_their_interfaces() {
        assert_rule(
            &NarrowJsonStreamerAutowiringType::default(),
            "<?php
use Symfony\\Component\\JsonStreamer\\JsonStreamReader;
use Symfony\\Component\\JsonStreamer\\JsonStreamWriter;
use Symfony\\Component\\TypeInfo\\Type;
final class SomeService
{
    public function __construct(
        private JsonStreamWriter $jsonStreamWriter,
        private JsonStreamReader $jsonStreamReader,
    ) {
    }

    public function roundTrip(array $data): mixed
    {
        $json = (string) $this->jsonStreamWriter->write($data, Type::array());

        return $this->jsonStreamReader->read($json, Type::array());
    }
}",
            "<?php
use Symfony\\Component\\JsonStreamer\\JsonStreamReader;
use Symfony\\Component\\JsonStreamer\\JsonStreamWriter;
use Symfony\\Component\\TypeInfo\\Type;
final class SomeService
{
    public function __construct(
        private \\Symfony\\Component\\JsonStreamer\\StreamWriterInterface $jsonStreamWriter,
        private \\Symfony\\Component\\JsonStreamer\\StreamReaderInterface $jsonStreamReader,
    ) {
    }

    public function roundTrip(array $data): mixed
    {
        $json = (string) $this->jsonStreamWriter->write($data, Type::array());

        return $this->jsonStreamReader->read($json, Type::array());
    }
}",
        );
    }

    #[test]
    fn leaves_a_writer_with_read_called_on_it_untouched() {
        let source = "<?php
use Symfony\\Component\\JsonStreamer\\JsonStreamWriter;
final class SomeService
{
    public function __construct(private JsonStreamWriter $jsonStreamWriter)
    {
    }

    public function run(string $json): mixed
    {
        return $this->jsonStreamWriter->read($json);
    }
}";
        assert_rule(&NarrowJsonStreamerAutowiringType::default(), source, source);
    }

    #[test]
    fn leaves_a_returned_writer_untouched() {
        let source = "<?php
use Symfony\\Component\\JsonStreamer\\JsonStreamWriter;
final class SomeService
{
    public function __construct(private JsonStreamWriter $jsonStreamWriter)
    {
    }

    public function getWriter(): JsonStreamWriter
    {
        return $this->jsonStreamWriter;
    }
}";
        assert_rule(&NarrowJsonStreamerAutowiringType::default(), source, source);
    }

    const WRITER: &str = "JsonStreamWriter $writer";
    const INTERFACE: &str = "\\Symfony\\Component\\JsonStreamer\\StreamWriterInterface $writer";

    /// A class with a method writing by a writer parameter of the type.
    fn class(class_attribute: &str, extends: &str, method: &str, parameter: &str) -> String {
        format!(
            "<?php\nuse Symfony\\Bundle\\FrameworkBundle\\Controller\\AbstractController;\nuse Symfony\\Component\\HttpKernel\\Attribute\\AsController;\nuse Symfony\\Component\\JsonStreamer\\JsonStreamWriter;\nuse Symfony\\Component\\Routing\\Attribute\\Route;\nuse Symfony\\Contracts\\Service\\Attribute\\Required;\n{class_attribute}\nclass SomeClass{extends}\n{{\n    {method} function run({parameter}): string\n    {{\n        return (string) $writer->write([]);\n    }}\n}}"
        )
    }

    #[test]
    fn narrows_a_controller_action() {
        for (attribute, extends, method) in [
            ("", " extends AbstractController", "public"),
            ("#[AsController]", "", "public"),
            ("#[Route('/run')]", "", "public"),
            ("", "", "#[Route('/run')] public"),
        ] {
            assert_rule(
                &NarrowJsonStreamerAutowiringType::default(),
                &class(attribute, extends, method, WRITER),
                &class(attribute, extends, method, INTERFACE),
            );
        }
    }

    #[test]
    fn leaves_other_methods_untouched() {
        for (attribute, extends, method) in [
            ("", "", "public"),
            ("", " extends AbstractController", "private"),
            ("", " extends AbstractController", "public static"),
            ("", " extends AbstractController", "#[Required] public"),
            ("", " extends AbstractController", "/** @required */ public"),
        ] {
            let source = class(attribute, extends, method, WRITER);
            assert_rule(&NarrowJsonStreamerAutowiringType::default(), &source, &source);
        }
    }
}
