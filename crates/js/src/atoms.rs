//! Nazwy znane silnikowi, z numerami ustalonymi w czasie kompilacji.
//! Słowa kluczowe stoją na początku, w kolejności `Tok`.
#![allow(non_upper_case_globals)]

use crate::value::{PropKey, StrId};

macro_rules! atoms {
    ($($id:ident $s:literal)*; $($sym:ident $desc:literal)*) => {
        #[allow(non_camel_case_types, dead_code, clippy::enum_variant_names)]
        #[repr(u32)]
        enum Ix { $($id,)* $($sym,)* }
        $(#[allow(dead_code)] pub const $id: PropKey = PropKey(Ix::$id as u32);)*
        $(#[allow(dead_code)] pub const $sym: PropKey = PropKey(Ix::$sym as u32);)*
        pub const NAMES: &[&str] = &[$($s,)*];
        pub const SYMBOLS: &[&str] = &[$($desc,)*];
    };
}

atoms! {
    break_ "break" case "case" catch "catch" class "class" const_ "const" continue_ "continue"
    debugger "debugger" default "default" delete "delete" do_ "do" else_ "else" enum_ "enum"
    export "export" extends "extends" false_ "false" finally "finally" for_ "for" function "function"
    if_ "if" import "import" in_ "in" instanceof "instanceof" new "new" null "null" return_ "return"
    super_ "super" switch "switch" this "this" throw "throw" true_ "true" try_ "try" typeof_ "typeof"
    var "var" void "void" while_ "while" with "with"

    empty "" let_ "let" static_ "static" yield_ "yield" await_ "await" async_ "async" of "of" get "get" set "set"
    implements "implements" interface "interface" package "package" private "private" protected "protected"
    public "public" as_ "as" from "from" eval "eval" arguments "arguments" target "target" meta "meta"
    constructor "constructor" prototype "prototype" proto "__proto__" new_target "new.target" active_fn "%fn"
    completion "%completion" default_export "*default*" star "*" accessor "accessor" using "using" defer "defer" source "source"
    undefined "undefined" NaN "NaN" Infinity "Infinity"
    length "length" name "name" message "message" stack "stack" cause "cause" errors "errors" error "error" suppressed "suppressed"
    to_string "toString" value_of "valueOf" to_json "toJSON" join "join" call "call" apply "apply" bind "bind"
    value "value" done "done" next "next" writable "writable" enumerable "enumerable" configurable "configurable"
    object "object" boolean "boolean" number "number" string "string" symbol "symbol" bigint "bigint"
    has "has" delete_property "deleteProperty" define_property "defineProperty" own_keys "ownKeys"
    get_own_property_descriptor "getOwnPropertyDescriptor" get_prototype_of "getPrototypeOf"
    set_prototype_of "setPrototypeOf" is_extensible "isExtensible" prevent_extensions "preventExtensions"
    construct "construct" callee "callee" caller "caller" index "index" input "input" groups "groups" indices "indices"
    raw "raw" last_index "lastIndex" exec "exec" flags "flags" global "global" ignore_case "ignoreCase"
    multiline "multiline" dot_all "dotAll" unicode "unicode" unicode_sets "unicodeSets" sticky "sticky" has_indices "hasIndices"
    then "then" resolve "resolve" status "status" reason "reason" fulfilled "fulfilled" rejected "rejected"
    promise "promise" reject "reject" revoke "revoke" proxy "proxy" add "add" keys "keys" size "size"
    url "url" global_this "globalThis" anonymous "anonymous" max_byte_length "maxByteLength"
    byte_length "byteLength" byte_offset "byteOffset" buffer "buffer" at "at" json_raw "rawJSON" concat "concat"
    read "read" written "written" alphabet "alphabet" last_chunk_handling "lastChunkHandling" omit_padding "omitPadding"
    base64 "base64" base64url "base64url" hour "hour" dispose_name "dispose" with_ "%with" fields "%fields" static_init "%static"
    mode "mode" padding "padding" module "module" use_strict "use strict" throw_method "%throw"

    d_iterator "Symbol.iterator" d_async_iterator "Symbol.asyncIterator" d_has_instance "Symbol.hasInstance"
    d_to_primitive "Symbol.toPrimitive" d_to_string_tag "Symbol.toStringTag" d_species "Symbol.species"
    d_is_concat_spreadable "Symbol.isConcatSpreadable" d_unscopables "Symbol.unscopables" d_match "Symbol.match"
    d_match_all "Symbol.matchAll" d_replace "Symbol.replace" d_search "Symbol.search" d_split "Symbol.split"
    d_dispose "Symbol.dispose" d_async_dispose "Symbol.asyncDispose" d_brand "#brand"
    ;
    sym_iterator "Symbol.iterator" sym_async_iterator "Symbol.asyncIterator" sym_has_instance "Symbol.hasInstance"
    sym_to_primitive "Symbol.toPrimitive" sym_to_string_tag "Symbol.toStringTag" sym_species "Symbol.species"
    sym_is_concat_spreadable "Symbol.isConcatSpreadable" sym_unscopables "Symbol.unscopables" sym_match "Symbol.match"
    sym_match_all "Symbol.matchAll" sym_replace "Symbol.replace" sym_search "Symbol.search" sym_split "Symbol.split"
    sym_dispose "Symbol.dispose" sym_async_dispose "Symbol.asyncDispose"
}

impl PropKey {
    /// Napis nazwy; tylko dla kluczy, które nie są indeksami ani symbolami.
    pub(crate) const fn str(self) -> StrId {
        StrId(self.0)
    }
    /// Numer symbolu wbudowanego jako wartość.
    pub(crate) const fn sym(self) -> crate::value::Value {
        crate::value::Value::sym(self.0)
    }
}
