(line_comment) @comment
(string_literal) @string
(integer_literal) @number
(float_literal) @number
(boolean_literal) @boolean
(type_identifier) @type
(primitive_type) @type.builtin
(field_identifier) @property
(function_item name: (identifier) @function)
(call_expression function: (identifier) @function)
(attribute_item) @attribute
(mutable_specifier) @keyword
["fn" "let" "pub" "struct" "enum" "impl" "trait" "for" "in" "if" "else" "while" "match" "return" "break" "continue" "async" "await" "as" "where"] @keyword
((identifier) @keyword (#any-of? @keyword "import" "comptime" "is"))
