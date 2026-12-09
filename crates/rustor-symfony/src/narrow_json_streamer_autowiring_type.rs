//! Retypes an autowired JsonStreamWriter or JsonStreamReader, deprecated in Symfony 8.2, to its interface when only
//! write() or read() is called on it.

use php_parser::ast::Node;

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
pub struct NarrowJsonStreamerAutowiringType;

impl Rule for NarrowJsonStreamerAutowiringType {
    fn name(&self) -> &'static str {
        "narrow-json-streamer-autowiring-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        narrow_autowired_parameters(context.arena, root, NARROWED);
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
            &NarrowJsonStreamerAutowiringType,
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
        assert_rule(&NarrowJsonStreamerAutowiringType, source, source);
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
        assert_rule(&NarrowJsonStreamerAutowiringType, source, source);
    }
}
