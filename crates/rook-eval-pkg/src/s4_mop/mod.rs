// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.6 `methods::` S4 Meta-Object Protocol and `ReferenceClasses` (`s4_mop`).
//!
//! Implements virtual classes, class unions, prototypes, validity hooks, `initialize`, coercions,
//! shortest-distance lexicographic multi-dispatch, `callNextMethod` / `callGeneric`, all eight S4
//! group generics, `setOldClass`, `setRefClass`, and `O(1)`-guarded internal generic dispatch.

/// `setClass`, `setClassUnion`, `setOldClass`, prototypes, `validObject`, `initialize`, and `new`.
///
pub mod classes;
/// `setAs`, `as`, `canCoerce`, `extends`, `slot`, `slotNames`, `.hasSlot`, `isS4`, and `is`.
///
pub mod coercion_slots;
/// `setGeneric`, `setMethod`, C3/BFS multiple-dispatch solver, `callNextMethod`, `callGeneric`.
///
pub mod generics_dispatch;
/// `is.na<-`, `length<-`, `xtfrm`, `try_dispatch_internal_generic`, and S4/S3 group dispatch.
///
pub mod internal_generics;
/// `selectMethod`, `getMethod`, `findMethod`, `showMethods`, `getClass`, and `remove*` builtins.
///
pub mod introspection;
/// `ReferenceClasses` instance methods (`$field`, `$copy`, `$show`) and `callSuper()`.
///
pub mod refclass_ops;
/// `setRefClass`, `$new`, `$methods`, `$fields`, `$lock`, `$accessors`, `$`, and `$<-`.
///
pub mod refclasses;

pub use classes::{
    build_class_representation, build_s4_prototype_instance, default_old_class_prototype,
    default_s4_initialize, default_s4_slot_value, eval_new_s4_or_ref, is_s4_virtual_class,
    run_valid_object, s4_extends_chain, s4_merged_prototype,
};
pub use coercion_slots::{
    eval_is_na_assign, eval_length_assign, eval_sort_classed_via_xtfrm, eval_xtfrm_default,
    s4_can_coerce, try_dispatch_cbind_rbind, try_dispatch_internal_generic, try_oop_group_dispatch,
    try_oop_unary_op,
};
pub use generics_dispatch::{
    dispatch_s4_standard_generic_full, has_s4_method_for_receiver, infer_promoted_s4_params,
    invoke_s4_method_with_ctx, make_standard_generic_closure, normalize_s4_signature,
    try_dispatch_s4_direct,
};
pub use introspection::eval_s4_introspection_builtin;
pub use refclasses::{
    assign_ref_class_field, build_ref_generator_object, eval_ref_class_dollar,
    instantiate_ref_class,
};
pub use rook_eval_core::core_types::{
    RefClassDef, RefFieldSpec, S4_ANY_DISTANCE, S4ActiveContext, S4CoerceDef,
    is_base_data_slot_class,
};

use rook_error::RookResult;
use rook_eval_core::coerce::{combine_c, to_chr_vec};
use rook_eval_core::value::{EvalFlow, EvalOutput, FlowResult, RVal, rt_err};
use rook_eval_core::vm::Vm;

/// All eight R 4.6 S4 group generic families (`methods::getGroup`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum S4GroupKind {
    /// Arithmetic binary/unary operators (`+`, `-`, `*`, `^`, `%%`, `%/%`, `/`).
    Arith,
    /// Relational comparison operators (`==`, `>`, `<`, `!=`, `<=`, `>=`).
    Compare,
    /// Elementwise logical operators (`&`, `|`).
    Logic,
    /// Umbrella binary/unary operator group encompassing `Arith`, `Compare`, and `Logic`.
    Ops,
    /// Unary mathematical functions (`abs`, `sqrt`, `exp`, `log`, trig, `cumsum`, `gamma`, etc.).
    Math,
    /// Two-argument rounding mathematical functions (`round`, `signif`).
    Math2,
    /// Reduction summary generics (`max`, `min`, `range`, `prod`, `sum`, `any`, `all`).
    Summary,
    /// Complex-plane component functions (`Arg`, `Conj`, `Im`, `Mod`, `Re`).
    Complex,
}

impl S4GroupKind {
    /// Canonical R S4 group generic name.
    ///
    /// # Returns
    /// Static S4 group name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Arith => "Arith",
            Self::Compare => "Compare",
            Self::Logic => "Logic",
            Self::Ops => "Ops",
            Self::Math => "Math",
            Self::Math2 => "Math2",
            Self::Summary => "Summary",
            Self::Complex => "Complex",
        }
    }

    /// Parses a group generic name string into [`S4GroupKind`].
    ///
    /// # Arguments
    /// * `name` - Candidate S4 group generic name.
    ///
    /// # Returns
    /// `Some(S4GroupKind)` when `name` names one of the 8 S4 group generics.
    #[must_use]
    pub fn from_group_name(name: &str) -> Option<Self> {
        match name {
            "Arith" => Some(Self::Arith),
            "Compare" => Some(Self::Compare),
            "Logic" => Some(Self::Logic),
            "Ops" => Some(Self::Ops),
            "Math" => Some(Self::Math),
            "Math2" => Some(Self::Math2),
            "Summary" => Some(Self::Summary),
            "Complex" => Some(Self::Complex),
            _ => None,
        }
    }

    /// Classifies a primitive operator or math/summary/complex function into enclosing S4 groups.
    ///
    /// # Arguments
    /// * `op` - Primitive function name.
    ///
    /// # Returns
    /// Ordered slice of enclosing S4 group generics from most specific to most general.
    #[must_use]
    pub fn enclosing_groups(op: &str) -> &'static [Self] {
        match op {
            "+" | "-" | "*" | "/" | "^" | "%%" | "%/%" => &[Self::Arith, Self::Ops],
            "==" | "!=" | "<" | "<=" | ">" | ">=" => &[Self::Compare, Self::Ops],
            "&" | "|" => &[Self::Logic, Self::Ops],
            "abs" | "sign" | "sqrt" | "floor" | "ceiling" | "trunc" | "cummax" | "cummin"
            | "cumprod" | "cumsum" | "exp" | "expm1" | "log" | "log10" | "log2" | "log1p"
            | "cos" | "cosh" | "cospi" | "sin" | "sinh" | "sinpi" | "tan" | "tanh" | "tanpi"
            | "acos" | "acosh" | "asin" | "asinh" | "atan" | "atanh" | "gamma" | "lgamma"
            | "digamma" | "trigamma" => &[Self::Math],
            "round" | "signif" => &[Self::Math2],
            "max" | "min" | "range" | "prod" | "sum" | "any" | "all" => &[Self::Summary],
            "Arg" | "Conj" | "Im" | "Mod" | "Re" => &[Self::Complex],
            _ => &[],
        }
    }

    /// Returns canonical S4 dispatch formal parameter names for this group generic.
    ///
    /// # Returns
    /// Parameter name vector (`["e1", "e2"]`, `["x"]`, `["x", "digits"]`, or `["z"]`).
    #[must_use]
    pub fn default_param_names(self) -> Vec<String> {
        match self {
            Self::Arith | Self::Compare | Self::Logic | Self::Ops => {
                vec!["e1".to_owned(), "e2".to_owned()]
            }
            Self::Math | Self::Summary => vec!["x".to_owned()],
            Self::Math2 => vec!["x".to_owned(), "digits".to_owned()],
            Self::Complex => vec!["z".to_owned()],
        }
    }
}

/// Returns `true` when `cls` is a built-in R virtual class (`VIRTUAL`, `ANY`, `vector`, etc.).
///
/// # Arguments
/// * `cls` - Candidate class name.
///
/// # Returns
/// `true` when `cls` is intrinsically virtual.
#[must_use]
pub fn is_builtin_virtual_class(cls: &str) -> bool {
    matches!(
        cls,
        "VIRTUAL"
            | "ANY"
            | "missing"
            | "vector"
            | "oldClass"
            | "language"
            | "envRefClass"
            | "refClass"
    )
}

/// Returns `true` when `name` is handled by [`eval_s4_mop_builtin`].
///
/// # Arguments
/// * `name` - Builtin function name.
///
/// # Returns
/// `true` when `name` belongs to the S4 MOP or `ReferenceClasses` suite.
#[must_use]
pub fn is_s4_mop_builtin_name(name: &str) -> bool {
    matches!(
        name,
        "registerS3method"
            | "setClass"
            | "setClassUnion"
            | "isVirtualClass"
            | "prototype"
            | "setValidity"
            | "validObject"
            | "initialize"
            | "setGeneric"
            | "standardGeneric"
            | "signature"
            | "setMethod"
            | "setReplaceMethod"
            | "callNextMethod"
            | "callGeneric"
            | "new"
            | "slot"
            | "slotNames"
            | ".hasSlot"
            | "isS4"
            | "is"
            | "setAs"
            | "as"
            | "as<-"
            | "canCoerce"
            | "extends"
            | "selectMethod"
            | "findMethod"
            | "getMethod"
            | "hasMethod"
            | "existsMethod"
            | "showMethods"
            | "isGeneric"
            | "getGenerics"
            | "getClass"
            | "getClassDef"
            | "getClasses"
            | "removeClass"
            | "removeGeneric"
            | "removeMethod"
            | "setOldClass"
            | "setRefClass"
            | "callSuper"
            | ".rook_refgen_op"
            | ".rook_refinst_op"
            | ".rook_ref_call_super"
    )
}

/// Dispatches all `methods::` S4 Meta-Object Protocol and `setRefClass` builtins.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin function name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// Builtin [`EvalOutput`].
///
/// # Errors
/// Propagates S4 class, coercion, method dispatch, validity, or `ReferenceClasses` errors.
pub fn eval_s4_mop_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult {
    match name {
        "registerS3method" | "setClass" | "setClassUnion" | "isVirtualClass" | "prototype"
        | "setValidity" | "validObject" | "initialize" | "new" | "setOldClass" => {
            classes::eval_s4_class_builtin(vm, name, args, env_id)
        }
        "setGeneric" => generics_dispatch::eval_set_generic(vm, &args, env_id),
        "standardGeneric" => {
            let gname = args
                .first()
                .and_then(|(_, v)| to_chr_vec(v).ok())
                .and_then(|v| v.first().cloned().flatten())
                .ok_or_else(|| rt_err("missing generic name"))?;
            dispatch_s4_standard_generic_full(vm, &gname, env_id)
        }
        "signature" => {
            let mut warns = Vec::new();
            combine_c(&args, &mut warns)
                .map_err(EvalFlow::from)
                .and_then(|res| {
                    vm.flush_warnings(warns, env_id)
                        .map(|()| EvalOutput::vis(res))
                })
        }
        "setMethod" => generics_dispatch::eval_set_method(vm, &args, false, env_id),
        "setReplaceMethod" => generics_dispatch::eval_set_method(vm, &args, true, env_id),
        "callNextMethod" => generics_dispatch::eval_call_next_method(vm, &args, env_id),
        "callGeneric" => generics_dispatch::eval_call_generic(vm, &args, env_id),
        "slot" | "slotNames" | ".hasSlot" | "isS4" | "is" | "setAs" | "as" | "as<-"
        | "canCoerce" | "extends" => {
            coercion_slots::eval_s4_slot_or_coerce_builtin(vm, name, &args, env_id)
        }
        "selectMethod" | "findMethod" | "getMethod" | "hasMethod" | "existsMethod"
        | "showMethods" | "isGeneric" | "getGenerics" | "getClass" | "getClassDef"
        | "getClasses" | "removeClass" | "removeGeneric" | "removeMethod" => {
            introspection::eval_s4_introspection_builtin(vm, name, &args)
        }
        "setRefClass" => refclasses::eval_set_ref_class(vm, &args, env_id),
        ".rook_refgen_op" => refclasses::eval_refgen_op(vm, &args, env_id),
        ".rook_refinst_op" => refclass_ops::eval_refinst_op(vm, &args, env_id),
        ".rook_ref_call_super" => refclass_ops::eval_ref_call_super(vm, &args, env_id),
        _ => Err(rt_err("'callSuper' can only be called inside a ReferenceClass method").into()),
    }
}

/// Extracts a required non-empty class name argument `(tag, pos)` or fails with `missing_msg`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` argument slice.
/// * `tag` - Named parameter tag.
/// * `pos` - 0-based positional fallback index.
/// * `missing_msg` - Error message emitted when the argument is omitted.
///
/// # Returns
/// Extracted class name string.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] when missing, non-character, or empty.
pub(super) fn extract_req_class_name(
    args: &[(Option<String>, RVal)],
    tag: &str,
    pos: usize,
    missing_msg: &str,
) -> RookResult<String> {
    Vm::arg_by_tag_or_pos(args, tag, pos)
        .map_or_else(|| Err(rt_err(missing_msg)), extract_class_name_arg)
}

/// Extracts a non-empty class name string from a character vector or `classRepresentation` S4.
///
/// # Arguments
/// * `val` - Class name or `classRepresentation` [`RVal`].
///
/// # Returns
/// Extracted class name string.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] when `val` is missing or empty.
pub(super) fn extract_class_name_arg(val: &RVal) -> RookResult<String> {
    if let RVal::S4(s4) = val
        && s4.class_name == "classRepresentation"
    {
        let cname_slot = s4.slots.get("className").unwrap_or(&RVal::Null);
        return extract_class_name_arg(cname_slot);
    }
    to_chr_vec(val)?
        .first()
        .cloned()
        .flatten()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| rt_err("missing or empty class name"))
}
