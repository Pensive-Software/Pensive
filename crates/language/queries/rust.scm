; Upstream groups literals as constants. Preserve their language roles so each
; theme can distinguish numbers, boolean keywords, and named constants.
(integer_literal) @number
(float_literal) @number
(boolean_literal) @keyword
(primitive_type) @keyword
(self) @keyword

; Traits are interfaces, and an associated function without `self` is static,
; as rust-analyzer's semantic tokens classify them.
(enum_item name: (type_identifier) @type.enum)
(trait_item name: (type_identifier) @type.interface)
(impl_item
  body: (declaration_list (function_item name: (identifier) @method.static)))
(trait_item
  body: (declaration_list
    [(function_item name: (identifier) @method.static)
     (function_signature_item name: (identifier) @method.static)]))
[(function_item
   name: (identifier) @function
   parameters: (parameters (self_parameter)))
 (function_signature_item
   name: (identifier) @function
   parameters: (parameters (self_parameter)))]
