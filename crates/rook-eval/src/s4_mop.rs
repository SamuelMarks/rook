// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.6 `methods::` S4 Meta-Object Protocol and `ReferenceClasses` (`rook-eval::s4_mop`).
//!
//! Implements virtual classes, class unions (`setClassUnion`), prototypes (`prototype`),
//! validity hooks (`setValidity`, `validObject`), `initialize(.Object, ...)`, coercions
//! (`setAs`, `as`, `canCoerce`, `extends`), shortest-distance lexicographic multi-dispatch,
//! `callNextMethod` / `callGeneric`, `setReplaceMethod`, all eight S4 group generics,
//! `setOldClass`, `setRefClass`, and `O(1)`-guarded internal generic dispatch.

use crate::coerce::{
    combine_c, to_chr_vec, to_cplx_vec, to_dbl_vec, to_int_vec, to_lgl_vec, to_raw_vec,
};
use crate::format::format_rval_for_print;
use crate::hooks_srcref::parse_nonneg_u64_len;
use crate::oop::{S4ClassDef, S4GenericDef, S4MethodDef};
use crate::subset::eval_subset_single;
use crate::value::{
    AtomicStorage, ClosureVal, EvalFlow, EvalOutput, FlowResult, FormalSpec, LangCall, ListBox,
    RAttrs, RVal, S4Box, VecBox, rt_err,
};
use crate::vm::{S3ActiveContext, VarSlot, Vm};
use rook_core::{ActiveBindingId, RComplex, RDouble, RInteger, RLogical};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;

/// Inheritance distance assigned to `"ANY"` during S4 multiple-dispatch scoring.
pub const S4_ANY_DISTANCE: usize = 10_000;

/// Active S4 method dispatch frame metadata supporting `callNextMethod()`, `callGeneric()`,
/// `.Generic`, `.defined`, `.target`, `.Method`, and `.nextMethod`.
#[derive(Debug, Clone)]
pub struct S4ActiveContext {
    /// Active S4 generic function name (`.Generic`).
    pub generic: String,
    /// Ordered dispatch formal parameter names.
    pub param_names: Vec<String>,
    /// Formal signature of the currently executing S4 method (`.defined`).
    pub defined_sig: Vec<String>,
    /// Primary runtime class signature at the call site (`.target`).
    pub target_sig: Vec<String>,
    /// Remaining `(defined_sig, method_callable)` chain in strictly non-decreasing distance order.
    pub remaining_chain: Vec<(Vec<String>, RVal)>,
    /// Evaluated `(optional_tag, RVal)` arguments forwarded from the generic call site.
    pub forwarded_args: Vec<(Option<String>, RVal)>,
    /// Dynamic caller/search environment identifier.
    pub search_env: u32,
}

/// Registered S4 coercion entry (`setAs(from, to, def, replace)`).
#[derive(Debug, Clone)]
pub struct S4CoerceDef {
    /// Forward coercion callable `function(from) ...`.
    pub def_fn: RVal,
    /// Optional replacement coercion callable `function(from, value) ...`.
    pub replace_fn: Option<RVal>,
}

/// Field declaration inside a [`RefClassDef`] (`setRefClass`).
#[derive(Debug, Clone)]
pub enum RefFieldSpec {
    /// Value field constrained to `expected_class` (`"ANY"` when untyped).
    TypedClass(
        /// Required S4 / base class name.
        String,
    ),
    /// Computed accessor field backed by `makeActiveBinding` (`function(v) ...`).
    ActiveAccessor(
        /// Accessor closure definition.
        RVal,
    ),
}

/// Registered `ReferenceClasses` (`setRefClass`) schema stored on [`Vm`].
#[derive(Debug, Clone)]
pub struct RefClassDef {
    /// Reference class name.
    pub name: String,
    /// Direct and inherited field specifications in declaration order.
    pub fields: BTreeMap<String, RefFieldSpec>,
    /// Direct superclass names (`contains`).
    pub contains: Vec<String>,
    /// Direct method table `(method_name -> closure_rval)` defined directly on this class.
    pub direct_methods: BTreeMap<String, RVal>,
    /// Merged direct and inherited method table `(method_name -> (defining_class, closure_rval))`.
    pub methods: BTreeMap<String, (String, RVal)>,
    /// Read-only field names locked after `$new(...)` construction via `$lock(...)`.
    pub locked_fields: BTreeSet<String>,
    /// Lexical environment in which `setRefClass` was called.
    pub defining_env: u32,
}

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
    /// Static S4 group name (`"Arith"`, `"Compare"`, `"Logic"`, `"Ops"`, `"Math"`, `"Math2"`, `"Summary"`, `"Complex"`).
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

    /// Classifies a primitive operator or math/summary/complex function into `(subgroup, optional_supergroup)`.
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

/// Returns `true` when `cls` is one of R's built-in base atomic or generic vector data classes
/// that carry a `.Data` slot when inherited via `contains`.
///
/// # Arguments
/// * `cls` - Class name to check.
///
/// # Returns
/// `true` for atomic/list vector storage classes.
#[must_use]
pub fn is_base_data_slot_class(cls: &str) -> bool {
    matches!(
        cls,
        "numeric" | "double" | "integer" | "logical" | "character" | "complex" | "raw" | "list"
    )
}

/// Returns `true` when `cls` is a built-in R virtual class (`VIRTUAL`, `ANY`, `vector`, `oldClass`, `missing`, `language`).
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

/// Returns canonical formal dispatch parameter names for built-in or standard S4 generics
/// when promoted automatically by `setMethod` or `setReplaceMethod`.
///
/// # Arguments
/// * `fname` - Function or operator name.
/// * `def_fn` - Supplied method definition closure.
///
/// # Returns
/// Non-empty vector of dispatch parameter names.
#[must_use]
pub fn infer_promoted_s4_params(fname: &str, def_fn: &RVal) -> Vec<String> {
    if let Some(grp) = S4GroupKind::from_group_name(fname) {
        return grp.default_param_names();
    }
    if let Some(first_grp) = S4GroupKind::enclosing_groups(fname).first() {
        return first_grp.default_param_names();
    }
    match fname {
        "initialize" => return vec![".Object".to_owned()],
        "show" => return vec!["object".to_owned()],
        "!" | "length" | "names" | "dim" | "dimnames" | "levels" | "is.na" | "is.nan" | "xtfrm"
        | "unlist" | "unique" | "duplicated" | "anyDuplicated" | "as.character" | "as.numeric"
        | "as.double" | "as.integer" | "as.logical" | "as.list" | "as.matrix" | "as.data.frame"
        | "rep" | "seq" | "sort" | "c" => return vec!["x".to_owned()],
        "$" | "@" => return vec!["x".to_owned(), "name".to_owned()],
        "[" | "[[" => return vec!["x".to_owned(), "i".to_owned(), "j".to_owned()],
        "[<-" | "[[<-" => {
            return vec![
                "x".to_owned(),
                "i".to_owned(),
                "j".to_owned(),
                "value".to_owned(),
            ];
        }
        "$<-" | "@<-" | "slot<-" => {
            return vec!["x".to_owned(), "name".to_owned(), "value".to_owned()];
        }
        _ if fname.ends_with("<-") => {
            if let RVal::Closure(cl) = def_fn {
                let non_dots: Vec<String> = cl
                    .params
                    .iter()
                    .filter(|p| !p.is_dots)
                    .map(|p| p.name.clone())
                    .collect();
                if non_dots.len() >= 2 {
                    return non_dots;
                }
            }
            return vec!["x".to_owned(), "value".to_owned()];
        }
        _ => {}
    }
    if let RVal::Closure(cl) = def_fn {
        let params: Vec<String> = cl
            .params
            .iter()
            .filter(|p| !p.is_dots)
            .map(|p| p.name.clone())
            .collect();
        if !params.is_empty() {
            return params;
        }
    }
    vec!["x".to_owned()]
}

/// Candidate S4 method ranked during multiple-dispatch resolution.
#[derive(Debug, Clone)]
struct RankedS4Candidate {
    /// Sum of per-argument inheritance distances.
    total_dist: usize,
    /// Per-argument inheritance distance vector for left-to-right lexicographic tie-breaking.
    per_arg_dist: Vec<usize>,
    /// Group generic depth (`0` for exact generic, `1` for subgroup, `2` for `Ops` supergroup).
    group_depth: usize,
    /// Declared formal class signature of this method.
    defined_sig: Vec<String>,
    /// Method callable [`RVal`].
    method_fn: RVal,
}

/// Constructs a valid default prototype [`RVal`] for well-known S3 `oldClass` hierarchies.
///
/// # Arguments
/// * `classes` - S3 class vector (`c("Sub", "Base")`).
///
/// # Returns
/// Prototype [`RVal`] carrying `class = classes`.
#[must_use]
pub fn default_old_class_prototype(classes: &[String]) -> RVal {
    let primary = classes.first().map_or("", String::as_str);
    match primary {
        "data.frame" => {
            let mut attrs = RAttrs {
                names: Some(Vec::new()),
                class: Some(classes.to_vec()),
                ..RAttrs::default()
            };
            attrs
                .custom
                .insert("row.names".to_owned(), RVal::int_vec(Vec::new()));
            RVal::List(Rc::new(ListBox {
                elems: Vec::new(),
                is_pairlist: false,
                is_expr_vec: false,
                attrs,
            }))
        }
        "Date" | "POSIXct" | "difftime" => RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Double(Vec::new()),
            RAttrs {
                class: Some(classes.to_vec()),
                ..RAttrs::default()
            },
        ))),
        "factor" | "ordered" => {
            let mut attrs = RAttrs {
                class: Some(classes.to_vec()),
                ..RAttrs::default()
            };
            attrs
                .custom
                .insert("levels".to_owned(), RVal::chr_vec(Vec::new()));
            RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Integer(Vec::new()),
                attrs,
            )))
        }
        _ => RVal::List(Rc::new(ListBox {
            elems: Vec::new(),
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                class: Some(classes.to_vec()),
                ..RAttrs::default()
            },
        })),
    }
}

/// Capitalizes the first ASCII character of `field` for `setRefClass` `$accessors` (`x` -> `X`).
///
/// # Arguments
/// * `field` - Field identifier.
///
/// # Returns
/// Capitalized suffix string.
#[must_use]
fn capitalize_accessor_name(field: &str) -> String {
    let split_idx = field.chars().next().map_or(0, char::len_utf8);
    let (head, tail) = field.split_at(split_idx);
    format!("{}{tail}", head.to_ascii_uppercase())
}

impl Vm {
    /// Returns `true` when `name` is handled by [`Self::eval_s4_mop_builtin`].
    ///
    /// # Arguments
    /// * `name` - Builtin function name.
    ///
    /// # Returns
    /// `true` when `name` belongs to the Phase 10 S4 MOP or `ReferenceClasses` suite.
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

    /// Evaluates `isVirtualClass(Class)` across built-in and registered S4 classes.
    ///
    /// # Arguments
    /// * `class_name` - Queried class name.
    ///
    /// # Returns
    /// `true` iff `class_name` is virtual.
    #[must_use]
    pub fn is_s4_virtual_class(&self, class_name: &str) -> bool {
        if let Some(def) = self.s4_classes.get(class_name) {
            return def.is_virtual;
        }
        is_builtin_virtual_class(class_name)
    }

    /// Computes all transitive superclass and union names that `class_name` extends
    /// (beginning with `class_name` itself) in breadth-first distance order.
    ///
    /// # Arguments
    /// * `class_name` - Starting class name.
    ///
    /// # Returns
    /// Ordered unique class hierarchy vector.
    #[must_use]
    pub fn s4_extends_chain(&self, class_name: &str) -> Vec<String> {
        let mut visited = BTreeSet::new();
        let mut order = Vec::new();
        let mut queue = VecDeque::new();
        queue.push_back(class_name.to_owned());
        while let Some(cur) = queue.pop_front() {
            if !visited.insert(cur.clone()) {
                continue;
            }
            order.push(cur.clone());
            if cur == "integer" {
                queue.push_back("numeric".to_owned());
                queue.push_back("vector".to_owned());
            } else if is_base_data_slot_class(&cur) {
                queue.push_back("vector".to_owned());
            }
            if let Some(def) = self.s4_classes.get(&cur) {
                for sup in &def.contains {
                    queue.push_back(sup.clone());
                }
            }
            for (uname, udef) in &self.s4_classes {
                if !udef.union_members.is_empty() && udef.union_members.iter().any(|m| m == &cur) {
                    queue.push_back(uname.clone());
                }
            }
        }
        order
    }

    /// Produces a valid default slot [`RVal`] for declared S4 slot type `expected_cls`.
    ///
    /// # Arguments
    /// * `expected_cls` - Declared slot class name.
    ///
    /// # Returns
    /// Default slot [`RVal`].
    #[must_use]
    pub fn default_s4_slot_value(&self, expected_cls: &str) -> RVal {
        match expected_cls {
            "numeric" | "double" => return RVal::dbl_vec(Vec::new()),
            "integer" => return RVal::int_vec(Vec::new()),
            "logical" => return RVal::lgl_vec(Vec::new()),
            "character" => return RVal::chr_vec(Vec::new()),
            "complex" => return RVal::cplx_vec(Vec::new()),
            "raw" => return RVal::raw_vec(Vec::new()),
            "list" => return RVal::list_with_names(Vec::new(), None),
            "matrix" => {
                return RVal::Atomic(Rc::new(VecBox::new(
                    AtomicStorage::Logical(Vec::new()),
                    RAttrs {
                        dim: Some(vec![0, 0]),
                        ..RAttrs::default()
                    },
                )));
            }
            "data.frame" | "Date" | "POSIXct" | "difftime" | "factor" | "ordered" => {
                return default_old_class_prototype(&[expected_cls.to_owned()]);
            }
            _ => {}
        }
        if let Some(def) = self.s4_classes.get(expected_cls) {
            if !def.union_members.is_empty() {
                if def.union_members.iter().any(|m| m == "NULL") {
                    return RVal::Null;
                }
                if let Some(first_m) = def
                    .union_members
                    .iter()
                    .find(|m| m.as_str() != expected_cls)
                {
                    return self.default_s4_slot_value(first_m);
                }
            }
            if let Some(proto_val) = def.prototype.get(".S3Prototype") {
                return proto_val.clone();
            }
            if !def.is_virtual {
                let sub_slots = self.s4_all_slots(expected_cls).unwrap_or_default();
                let mut map = BTreeMap::new();
                let proto = self.s4_merged_prototype(expected_cls);
                for (sn, st) in sub_slots {
                    let v = proto
                        .get(&sn)
                        .cloned()
                        .unwrap_or_else(|| self.default_s4_slot_value(&st));
                    map.insert(sn, v);
                }
                return RVal::S4(Rc::new(S4Box {
                    class_name: expected_cls.to_owned(),
                    slots: map,
                }));
            }
        }
        RVal::Null
    }

    /// Collects merged prototype slot defaults across all superclasses of `class_name`
    /// (superclass defaults first, overridden by subclass prototype entries).
    ///
    /// # Arguments
    /// * `class_name` - Registered S4 class name.
    ///
    /// # Returns
    /// Merged `(slot_name -> default_rval)` map.
    #[must_use]
    pub fn s4_merged_prototype(&self, class_name: &str) -> BTreeMap<String, RVal> {
        let mut out = BTreeMap::new();
        let Some(def) = self.s4_classes.get(class_name) else {
            return out;
        };
        for sup in &def.contains {
            out.extend(self.s4_merged_prototype(sup));
        }
        for (k, v) in &def.prototype {
            if k != ".S3Prototype" {
                out.insert(k.clone(), v.clone());
            }
        }
        out
    }

    /// Validates an S4 instance against its slot schema and all ancestor + direct `setValidity` hooks.
    ///
    /// # Arguments
    /// * `obj` - Target [`RVal`].
    /// * `test_only` - When `true`, returns `character` vector of problems instead of raising an error.
    /// * `complete` - When `true`, recursively validates nested S4 slot values.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// `TRUE` when valid, or `character` error vector when `test_only == true` and invalid.
    ///
    /// # Errors
    /// Raises [`EvalFlow::Error`] when `test_only == false` and validation fails, or if a validity closure errors.
    pub fn run_valid_object(
        &mut self,
        obj: &RVal,
        test_only: bool,
        complete: bool,
        env_id: u32,
    ) -> FlowResult<RVal> {
        let RVal::S4(s4) = obj else {
            return Ok(RVal::scalar_bool(true));
        };
        let cname = s4.class_name.clone();
        let mut problems: Vec<String> = Vec::new();
        if let Some(schema) = self.s4_all_slots(&cname) {
            for (sname, expected_cls) in &schema {
                match s4.slots.get(sname) {
                    None => problems.push(format!("missing slot \"{sname}\"")),
                    Some(sval) => {
                        if !matches!(sval, RVal::Null)
                            && !self.s4_value_matches_class(sval, expected_cls)
                        {
                            let classes = self.class_of(sval);
                            let got = classes.first().map_or("unknown", String::as_str);
                            problems.push(format!(
                                "invalid object for slot \"{sname}\" in class \"{cname}\": got class \"{got}\", should be or extend class \"{expected_cls}\""
                            ));
                        } else if matches!(sval, RVal::Null)
                            && expected_cls != "ANY"
                            && expected_cls != "NULL"
                            && !self.s4_value_matches_class(sval, expected_cls)
                            && self.s4_classes.contains_key(expected_cls)
                            && !self.is_s4_virtual_class(expected_cls)
                        {
                            problems.push(format!(
                                "invalid NULL object for slot \"{sname}\" in class \"{cname}\""
                            ));
                        }
                        if complete && matches!(sval, RVal::S4(_)) {
                            let sub_res = self.run_valid_object(sval, true, true, env_id)?;
                            if sub_res.typeof_str() == "character" {
                                problems.extend(
                                    to_chr_vec(&sub_res)
                                        .unwrap_or_default()
                                        .into_iter()
                                        .flatten(),
                                );
                            }
                        }
                    }
                }
            }
        }

        // Collect ancestor + self validity closures (only when structural slot checks passed!)
        if problems.is_empty() {
            let mut chain = self.s4_extends_chain(&cname);
            chain.reverse();
            for anc in chain {
                let vfn_opt = self.s4_classes.get(&anc).and_then(|d| d.validity.clone());
                if let Some(vfn) = vfn_opt {
                    let res = self
                        .invoke_evaluated_callable(vfn, vec![(None, obj.clone())], env_id)?
                        .value;
                    if res.typeof_str() == "logical"
                        && to_lgl_vec(&res).ok().as_deref() == Some(&[RLogical::True])
                    {
                        continue;
                    }
                    if res.typeof_str() == "character" {
                        let msgs: Vec<String> = to_chr_vec(&res)
                            .unwrap_or_default()
                            .into_iter()
                            .flatten()
                            .collect();
                        if msgs.is_empty() {
                            problems
                                .push("validity method returned empty character vector".to_owned());
                        } else {
                            problems.extend(msgs);
                        }
                    } else {
                        problems.push("validity method did not return TRUE".to_owned());
                    }
                }
            }
        }

        if problems.is_empty() {
            return Ok(RVal::scalar_bool(true));
        }
        if test_only {
            return Ok(RVal::chr_vec(problems.into_iter().map(Some).collect()));
        }
        Err(rt_err(format!(
            "invalid class \"{cname}\" object: {}",
            problems.join("; ")
        ))
        .into())
    }

    /// Applies default `methods::initialize(.Object, ...)` slot/superclass copying and runs `validObject`.
    ///
    /// # Arguments
    /// * `proto_obj` - Prototype-initialized [`RVal::S4`] instance.
    /// * `extra_args` - Additional `(optional_tag, RVal)` arguments passed to `new()` or `initialize()`.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// Initialized and validated [`RVal::S4`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] on unknown slot, slot type mismatch, or failed validity check.
    pub fn default_s4_initialize(
        &mut self,
        proto_obj: RVal,
        extra_args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult<RVal> {
        let RVal::S4(s4_rc) = proto_obj else {
            return Err(rt_err("default initialize requires an S4 .Object").into());
        };
        let cname = s4_rc.class_name.clone();
        let Some(schema) = self.s4_all_slots(&cname) else {
            return Err(rt_err(format!("'{cname}' is not a defined class")).into());
        };
        let mut slots = s4_rc.slots.clone();
        for (tag_opt, val) in extra_args {
            if let Some(k) = tag_opt {
                let Some(expected) = schema.get(&k) else {
                    return Err(rt_err(format!("invalid slot '{k}' for class '{cname}'")).into());
                };
                if !self.s4_value_matches_class(&val, expected) {
                    return Err(rt_err(format!(
                        "assignment of an object of class '{}' is not valid for slot '{k}'",
                        self.class_of(&val)
                            .first()
                            .map_or("unknown", String::as_str)
                    ))
                    .into());
                }
                slots.insert(k, val);
            } else if let RVal::S4(ref sup_s4) = val
                && self
                    .s4_inheritance_distance(&cname, &sup_s4.class_name)
                    .is_some()
            {
                for (sk, sv) in &sup_s4.slots {
                    slots.insert(sk.clone(), sv.clone());
                }
            } else if let Some(data_cls) = schema.get(".Data")
                && self.s4_value_matches_class(&val, data_cls)
            {
                slots.insert(".Data".to_owned(), val);
            }
        }
        let built = RVal::S4(Rc::new(S4Box {
            class_name: cname,
            slots,
        }));
        let _ = self.run_valid_object(&built, false, false, env_id)?;
        Ok(built)
    }

    /// Builds the bare prototype [`RVal::S4`] for `class_name` prior to `initialize(.Object, ...)`.
    ///
    /// # Arguments
    /// * `class_name` - Registered non-virtual S4 class name.
    ///
    /// # Returns
    /// Prototype-populated [`RVal::S4`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] if `class_name` is undefined or virtual.
    pub fn build_s4_prototype_instance(&self, class_name: &str) -> FlowResult<RVal> {
        if self.is_s4_virtual_class(class_name) {
            return Err(rt_err(format!(
                "trying to generate an object from a virtual class (\"{class_name}\")"
            ))
            .into());
        }
        let Some(schema) = self.s4_all_slots(class_name) else {
            return Err(rt_err(format!("'{class_name}' is not a defined class")).into());
        };
        let proto_map = self.s4_merged_prototype(class_name);
        let mut slots = BTreeMap::new();
        for (sname, expected_cls) in &schema {
            let v = proto_map
                .get(sname)
                .cloned()
                .unwrap_or_else(|| self.default_s4_slot_value(expected_cls));
            slots.insert(sname.clone(), v);
        }
        Ok(RVal::S4(Rc::new(S4Box {
            class_name: class_name.to_owned(),
            slots,
        })))
    }

    /// Instantiates `new(Class, ...)` supporting `ReferenceClasses`, virtual class guards,
    /// prototypes, custom `initialize(.Object, ...)` S4 methods, and `validObject`.
    ///
    /// # Arguments
    /// * `class_name` - Target class name.
    /// * `extra_args` - Remaining `(optional_tag, RVal)` constructor arguments.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// Constructed instance [`RVal`].
    ///
    /// # Errors
    /// Propagates virtual class, undefined class, slot type, `initialize`, or `validObject` errors.
    pub fn eval_new_s4_or_ref(
        &mut self,
        class_name: &str,
        extra_args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult<RVal> {
        if self.ref_classes.contains_key(class_name) {
            return self.instantiate_ref_class(class_name, extra_args, env_id);
        }
        let proto = self.build_s4_prototype_instance(class_name)?;
        if self.s4_generics.contains_key("initialize") {
            let mut call_args = Vec::with_capacity(extra_args.len().saturating_add(1));
            call_args.push((Some(".Object".to_owned()), proto.clone()));
            call_args.extend(extra_args.clone());
            if let Some(out) = self.try_dispatch_s4_direct(
                "initialize",
                core::slice::from_ref(&proto),
                call_args,
                Some(RVal::Builtin("initialize".to_owned())),
                env_id,
            )? {
                return Ok(out.value);
            }
        }
        self.default_s4_initialize(proto, extra_args, env_id)
    }

    /// Ranks all matching S4 methods across `(generic_name, depth)` pairs for `arg_classes_per_pos`.
    ///
    /// # Arguments
    /// * `generic_chain` - Ordered `(generic_name, group_depth)` slice.
    /// * `arg_classes_per_pos` - Runtime `class_of` hierarchy for each dispatch position.
    ///
    /// # Returns
    /// Sorted matching candidates + primary `(param_names, target_sig, default_fn)`.
    #[must_use]
    fn rank_s4_candidates(
        &self,
        generic_chain: &[(&str, usize)],
        arg_classes_per_pos: &[Vec<String>],
    ) -> (
        Vec<RankedS4Candidate>,
        Vec<String>,
        Vec<String>,
        Option<RVal>,
    ) {
        let missing_slice = [String::from("missing")];
        let mut candidates = Vec::new();
        let mut primary_params = Vec::new();
        let mut default_fn = None;
        for &(gname, depth) in generic_chain {
            let Some(gdef) = self.s4_generics.get(gname) else {
                continue;
            };
            if primary_params.is_empty() {
                primary_params.clone_from(&gdef.param_names);
            }
            if default_fn.is_none() {
                default_fn.clone_from(&gdef.default_fn);
            }
            let arity = gdef.param_names.len();
            for m in &gdef.methods {
                let mut total_dist: usize = 0;
                let mut per_arg = Vec::with_capacity(arity);
                let mut ok = true;
                for pos in 0..arity {
                    let req_cls = m.signature.get(pos).map_or("ANY", String::as_str);
                    let actuals = arg_classes_per_pos
                        .get(pos)
                        .map_or(missing_slice.as_slice(), Vec::as_slice);
                    let best_d = actuals
                        .iter()
                        .filter_map(|ac| self.s4_inheritance_distance(ac, req_cls))
                        .min();
                    if let Some(d) = best_d {
                        total_dist = total_dist.saturating_add(d);
                        per_arg.push(d);
                    } else {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    candidates.push(RankedS4Candidate {
                        total_dist,
                        per_arg_dist: per_arg,
                        group_depth: depth,
                        defined_sig: m.signature.clone(),
                        method_fn: m.method_fn.clone(),
                    });
                }
            }
        }
        candidates.sort_by(|a, b| {
            (a.total_dist, &a.per_arg_dist, a.group_depth).cmp(&(
                b.total_dist,
                &b.per_arg_dist,
                b.group_depth,
            ))
        });
        let target_sig: Vec<String> = (0..primary_params.len())
            .map(|i| {
                arg_classes_per_pos
                    .get(i)
                    .and_then(|v| v.first())
                    .map_or("missing", String::as_str)
                    .to_owned()
            })
            .collect();
        (candidates, primary_params, target_sig, default_fn)
    }

    /// Invokes a resolved S4 method callable with an attached [`S4ActiveContext`] for
    /// `callNextMethod()`, `callGeneric()`, `.Generic`, `.defined`, `.target`, and `.nextMethod`.
    ///
    /// # Arguments
    /// * `method_fn` - Winning S4 method callable.
    /// * `ctx` - Populated [`S4ActiveContext`].
    ///
    /// # Returns
    /// Method [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates evaluation flows from `method_fn`.
    pub fn invoke_s4_method_with_ctx(
        &mut self,
        method_fn: RVal,
        ctx: S4ActiveContext,
    ) -> FlowResult {
        if let RVal::Builtin(bname) = method_fn {
            let keep_s4_shell = matches!(
                bname.as_str(),
                "slot" | "slot<-" | "@<-" | "show" | "initialize"
            );
            let prim_args: Vec<(Option<String>, RVal)> = ctx
                .forwarded_args
                .into_iter()
                .map(|(t, v)| {
                    if !keep_s4_shell
                        && let RVal::S4(ref s4) = v
                        && let Some(data_v) = s4.slots.get(".Data").cloned()
                    {
                        (t, data_v)
                    } else {
                        (t, v)
                    }
                })
                .collect();
            self.builtin_s3_generic_stack.push(ctx.generic);
            let res = self.call_builtin(&bname, prim_args, ctx.search_env);
            let _ = self.builtin_s3_generic_stack.pop();
            return res;
        }
        let args = ctx.forwarded_args.clone();
        let caller_env = ctx.search_env;
        let prev_pending = self.pending_s4_ctx.replace(ctx);
        let res = self.invoke_evaluated_callable(method_fn, args, caller_env);
        self.pending_s4_ctx = prev_pending;
        res
    }

    /// Dispatches `standardGeneric(generic_name)` from an active generic frame `call_env`.
    ///
    /// # Arguments
    /// * `generic_name` - Registered S4 generic name.
    /// * `call_env` - Active generic activation frame id.
    ///
    /// # Returns
    /// Dispatched S4 method [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] when `generic_name` is unregistered or no method matches.
    pub fn dispatch_s4_standard_generic_full(
        &mut self,
        generic_name: &str,
        call_env: u32,
    ) -> FlowResult {
        let Some(gen_def) = self.s4_generics.get(generic_name).cloned() else {
            return Err(rt_err(format!("'{generic_name}' is not a registered S4 generic")).into());
        };
        let mut arg_vals: Vec<(Option<String>, RVal)> = Vec::new();
        let mut arg_classes_per_pos: Vec<Vec<String>> =
            Vec::with_capacity(gen_def.param_names.len());
        for pname in &gen_def.param_names {
            if self.is_var_missing(call_env, pname) {
                arg_classes_per_pos.push(vec!["missing".to_owned()]);
            } else {
                let val = self.lookup_var(call_env, pname, false)?;
                arg_classes_per_pos.push(self.class_of(&val));
                arg_vals.push((Some(pname.clone()), val));
            }
        }
        let has_dots = usize::try_from(call_env)
            .ok()
            .and_then(|i| self.envs.get(i))
            .is_some_and(|e| e.bindings.contains_key("..."));
        if has_dots {
            let dots = self.expand_dots_values(call_env)?;
            arg_vals.extend(dots);
        }

        let (ranked, param_names, target_sig, default_fn) =
            self.rank_s4_candidates(&[(generic_name, 0)], &arg_classes_per_pos);
        let mut chain: Vec<(Vec<String>, RVal)> = ranked
            .into_iter()
            .map(|c| (c.defined_sig, c.method_fn))
            .collect();
        if let Some(dfn) = default_fn {
            let any_sig = vec!["ANY".to_owned(); param_names.len()];
            chain.push((any_sig, dfn));
        }
        let Some((first_sig, first_fn)) = chain.first().cloned() else {
            return Err(rt_err(format!(
                "unable to find an inherited method for function '{generic_name}'"
            ))
            .into());
        };
        let remaining_chain = chain.get(1..).unwrap_or_default().to_vec();
        let ctx = S4ActiveContext {
            generic: generic_name.to_owned(),
            param_names,
            defined_sig: first_sig,
            target_sig,
            remaining_chain,
            forwarded_args: arg_vals,
            search_env: call_env,
        };
        self.invoke_s4_method_with_ctx(first_fn, ctx)
    }

    /// Attempts direct S4 dispatch on pre-evaluated `dispatch_args` across `(generic_name)` and any
    /// enclosing S4 group generics, falling back to `fallback_fn` in `remaining_chain` for `callNextMethod()`.
    ///
    /// # Arguments
    /// * `generic_name` - Invoked primitive/generic name (e.g. `"+"`, `"sqrt"`, `"length"`, `"show"`).
    /// * `dispatch_args` - Slice of arguments participating in S4 signature matching.
    /// * `forwarded_args` - Full `(optional_tag, RVal)` argument vector passed to the method.
    /// * `fallback_fn` - Optional primitive/default fallback placed at the tail of `remaining_chain`.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// `Ok(Some(EvalOutput))` if an S4 method matched, or `Ok(None)` when no S4 method applies.
    ///
    /// # Errors
    /// Propagates errors raised by the matched S4 method.
    pub fn try_dispatch_s4_direct(
        &mut self,
        generic_name: &str,
        dispatch_args: &[RVal],
        forwarded_args: Vec<(Option<String>, RVal)>,
        fallback_fn: Option<RVal>,
        env_id: u32,
    ) -> FlowResult<Option<EvalOutput>> {
        if self.s4_generics.is_empty()
            || self.builtin_s3_generic_stack.last().map(String::as_str) == Some(generic_name)
        {
            return Ok(None);
        }
        let groups = S4GroupKind::enclosing_groups(generic_name);
        let mut chain_names: Vec<(&str, usize)> =
            Vec::with_capacity(groups.len().saturating_add(1));
        chain_names.push((generic_name, 0));
        for (idx, grp) in groups.iter().enumerate() {
            chain_names.push((grp.as_str(), idx.saturating_add(1)));
        }
        if !chain_names
            .iter()
            .any(|(gname, _)| self.s4_generics.contains_key(*gname))
        {
            return Ok(None);
        }
        let arg_classes: Vec<Vec<String>> = dispatch_args
            .iter()
            .map(|v| {
                if matches!(v, RVal::MissingArg) {
                    vec!["missing".to_owned()]
                } else {
                    self.class_of(v)
                }
            })
            .collect();
        let (ranked, param_names, target_sig, default_fn) =
            self.rank_s4_candidates(&chain_names, &arg_classes);
        let mut ranked_iter = ranked.into_iter();
        let Some(first_cand) = ranked_iter.next() else {
            return Ok(None);
        };
        // Require at least one non-all-ANY S4 method match when dispatching on primitives!
        if !first_cand.defined_sig.iter().any(|s| s != "ANY") {
            return Ok(None);
        }
        let mut remaining_chain: Vec<(Vec<String>, RVal)> =
            ranked_iter.map(|c| (c.defined_sig, c.method_fn)).collect();
        if let Some(fb) = fallback_fn.or(default_fn) {
            remaining_chain.push((vec!["ANY".to_owned(); param_names.len()], fb));
        }
        let ctx = S4ActiveContext {
            generic: generic_name.to_owned(),
            param_names,
            defined_sig: first_cand.defined_sig,
            target_sig,
            remaining_chain,
            forwarded_args,
            search_env: env_id,
        };
        Ok(Some(
            self.invoke_s4_method_with_ctx(first_cand.method_fn, ctx)?,
        ))
    }

    /// Returns `true` when `recv` is an [`RVal::S4`] (or `oldClass` object) with a registered S4
    /// method on `generic_name`.
    ///
    /// # Arguments
    /// * `generic_name` - Target generic/setter name (e.g. `"[<-"`, `"$<-"`).
    /// * `recv` - Receiver [`RVal`].
    ///
    /// # Returns
    /// `true` when an S4 method matches `recv` at position `0`.
    #[must_use]
    pub fn has_s4_method_for_receiver(&self, generic_name: &str, recv: &RVal) -> bool {
        let Some(gdef) = self.s4_generics.get(generic_name) else {
            return false;
        };
        let classes = self.class_of(recv);
        gdef.methods.iter().any(|m| {
            m.signature.first().is_some_and(|req| {
                req != "ANY"
                    && classes
                        .iter()
                        .any(|c| self.s4_inheritance_distance(c, req).is_some())
            })
        })
    }

    /// Dispatches unary `+`, `-`, or `!` across S4 (`Arith` / `Ops` / `!`) and S3 (`Ops`) methods.
    ///
    /// # Arguments
    /// * `op_s` - Unary operator (`"+"`, `"-"`, or `"!"`).
    /// * `arg` - Evaluated operand [`RVal`].
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// `Ok(Some(EvalOutput))` if an S4 or S3 method handled the operator, else `Ok(None)`.
    ///
    /// # Errors
    /// Propagates errors from the dispatched method.
    pub fn try_oop_unary_op(
        &mut self,
        op_s: &str,
        arg: &RVal,
        env_id: u32,
    ) -> FlowResult<Option<EvalOutput>> {
        if !self.val_is_object(arg) {
            return Ok(None);
        }
        if matches!(arg, RVal::S4(_))
            && let Some(out) = self.try_dispatch_s4_direct(
                op_s,
                &[arg.clone(), RVal::MissingArg],
                vec![(None, arg.clone())],
                Some(RVal::Builtin(op_s.to_owned())),
                env_id,
            )?
        {
            return Ok(Some(out));
        }
        if let Some((mname, mfn, rem)) = self.find_s3_op_or_group(op_s, Some("Ops"), arg, env_id) {
            let ctx = S3ActiveContext {
                generic: op_s.to_owned(),
                method_name: mname,
                remaining_classes: rem,
                forwarded_args: vec![(None, arg.clone())],
                search_env: env_id,
            };
            return Ok(Some(self.invoke_s3_method_with_ctx(mfn, ctx)?));
        }
        if !matches!(arg, RVal::S4(_))
            && let Some(out) = self.try_dispatch_s4_direct(
                op_s,
                &[arg.clone(), RVal::MissingArg],
                vec![(None, arg.clone())],
                Some(RVal::Builtin(op_s.to_owned())),
                env_id,
            )?
        {
            return Ok(Some(out));
        }
        Ok(None)
    }

    /// Dispatches S4 (`Math`, `Math2`, `Complex`, `Summary`) and S3 (`Math`, `Complex`, `Summary`)
    /// group generic methods on `O(1)`-guarded classed/S4 arguments.
    ///
    /// # Arguments
    /// * `name` - Specific function name (`"sqrt"`, `"round"`, `"Re"`, `"sum"`, etc.).
    /// * `s3_group` - Corresponding S3 group generic name (`"Math"`, `"Complex"`, or `"Summary"`).
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// `Ok(Some(EvalOutput))` if an S4 or S3 group/specific method handled the call, else `Ok(None)`.
    ///
    /// # Errors
    /// Propagates errors from the dispatched S4 or S3 method.
    pub fn try_oop_group_dispatch(
        &mut self,
        name: &str,
        s3_group: &'static str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult<Option<EvalOutput>> {
        if self.builtin_s3_generic_stack.last().map(String::as_str) == Some(name) {
            return Ok(None);
        }
        let primary_opt = if s3_group == "Summary" {
            args.iter()
                .find(|(t, _)| t.as_deref() != Some("na.rm"))
                .map(|(_, v)| v)
        } else {
            args.first().map(|(_, v)| v)
        };
        let Some(a0) = primary_opt else {
            return Ok(None);
        };
        if !self.val_is_object(a0) {
            return Ok(None);
        }
        let s4_args: Vec<RVal> = if matches!(name, "round" | "signif") {
            let digits = Self::arg_by_tag_or_pos(args, "digits", 1)
                .cloned()
                .unwrap_or(RVal::MissingArg);
            vec![a0.clone(), digits]
        } else {
            vec![a0.clone()]
        };
        if matches!(a0, RVal::S4(_))
            && let Some(out) = self.try_dispatch_s4_direct(
                name,
                &s4_args,
                args.to_vec(),
                Some(RVal::Builtin(name.to_owned())),
                env_id,
            )?
        {
            return Ok(Some(out));
        }
        if let Some((mname, mfn, rem)) = self.find_s3_op_or_group(name, Some(s3_group), a0, env_id)
        {
            let ctx = S3ActiveContext {
                generic: name.to_owned(),
                method_name: mname,
                remaining_classes: rem,
                forwarded_args: args.to_vec(),
                search_env: env_id,
            };
            return Ok(Some(self.invoke_s3_method_with_ctx(mfn, ctx)?));
        }
        if !matches!(a0, RVal::S4(_))
            && let Some(out) = self.try_dispatch_s4_direct(
                name,
                &s4_args,
                args.to_vec(),
                Some(RVal::Builtin(name.to_owned())),
                env_id,
            )?
        {
            return Ok(Some(out));
        }
        Ok(None)
    }

    /// Checks `self.val_is_object(first)` in `O(1)` and dispatches S4 or S3 methods for `base::`
    /// single-receiver internal generics.
    ///
    /// Covers `length`, `length<-`, `names`, `names<-`, `dim`, `dim<-`, `dimnames`, `dimnames<-`,
    /// `levels`, `levels<-`, `c`, `unlist`, `rep`, `seq`, `unique`, `duplicated`, `anyDuplicated`,
    /// `xtfrm`, `sort`, `is.na`, `is.na<-`, `is.nan`, `mean`, `as.*`, `[`, `[[`, `[<-`, `[[<-`, and `$<-`.
    ///
    /// # Arguments
    /// * `name` - Primitive builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// `Ok(Some(EvalOutput))` if dispatched to an S3 or S4 method, `Ok(None)` for unclassed / default execution.
    ///
    /// # Errors
    /// Propagates errors from the dispatched S3/S4 method.
    #[allow(clippy::too_many_lines)]
    pub fn try_dispatch_internal_generic(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult<Option<EvalOutput>> {
        let is_internal_gen = matches!(
            name,
            "[" | "[["
                | "[<-"
                | "[[<-"
                | "$<-"
                | "length"
                | "length<-"
                | "names"
                | "names<-"
                | "dim"
                | "dim<-"
                | "dimnames"
                | "dimnames<-"
                | "levels"
                | "levels<-"
                | "c"
                | "unlist"
                | "rep"
                | "seq"
                | "unique"
                | "duplicated"
                | "anyDuplicated"
                | "xtfrm"
                | "sort"
                | "is.na"
                | "is.na<-"
                | "is.nan"
                | "mean"
                | "as.character"
                | "as.double"
                | "as.numeric"
                | "as.integer"
                | "as.logical"
                | "as.list"
                | "as.matrix"
                | "as.data.frame"
        );
        if !is_internal_gen {
            return Ok(None);
        }
        let recv_opt = match name {
            "seq" => Self::arg_by_tag_or_pos(args, "from", 0),
            "unlist" | "rep" | "unique" | "duplicated" | "anyDuplicated" | "xtfrm" | "sort"
            | "as.matrix" | "as.data.frame" => Self::arg_by_tag_or_pos(args, "x", 0),
            _ => args.first().map(|(_, v)| v),
        };
        let Some(first_v) = recv_opt else {
            return Ok(None);
        };
        // O(1) object bit fast-path: zero overhead on unclassed atomic/list/compact/altrep vectors!
        if !self.val_is_object(first_v) {
            return Ok(None);
        }
        let s3_gen = if name == "as.numeric" {
            "as.double"
        } else {
            name
        };
        if self.builtin_s3_generic_stack.last().map(String::as_str) == Some(name) {
            return Ok(None);
        }

        // ReferenceClass `$<-` in-place environment field mutation when no custom `$<-` S4 method is defined
        if name == "$<-"
            && let RVal::S4(s4) = first_v
            && self.ref_classes.contains_key(&s4.class_name)
            && !self.has_s4_method_for_receiver("$<-", first_v)
        {
            let fname = args
                .get(1)
                .and_then(|(_, v)| to_chr_vec(v).ok())
                .and_then(|v| v.first().cloned().flatten())
                .unwrap_or_default();
            let rhs = args.last().map_or(RVal::Null, |(_, v)| v.clone());
            self.assign_ref_class_field(first_v, &fname, rhs)?;
            return Ok(Some(EvalOutput::invis(first_v.clone())));
        }

        // 1. S4 formal object receiver: check S4 generic table first, then S3
        let dispatch_slice: Vec<RVal> = match name {
            "[" | "[[" => {
                let a1 = args.get(1).map_or(RVal::MissingArg, |(_, v)| v.clone());
                let a2 = args.get(2).map_or(RVal::MissingArg, |(_, v)| v.clone());
                vec![first_v.clone(), a1, a2]
            }
            "[<-" | "[[<-" => {
                let rhs = args.last().map_or(RVal::Null, |(_, v)| v.clone());
                let mid = args.len().saturating_sub(1);
                let mid_args = args.get(1..mid).unwrap_or_default();
                let a1 = mid_args
                    .first()
                    .map_or(RVal::MissingArg, |(_, v)| v.clone());
                let a2 = mid_args.get(1).map_or(RVal::MissingArg, |(_, v)| v.clone());
                vec![first_v.clone(), a1, a2, rhs]
            }
            "$<-" => {
                let k = args.get(1).map_or(RVal::MissingArg, |(_, v)| v.clone());
                let rhs = args.last().map_or(RVal::Null, |(_, v)| v.clone());
                vec![first_v.clone(), k, rhs]
            }
            _ if name.ends_with("<-") => {
                let rhs = args.last().map_or(RVal::Null, |(_, v)| v.clone());
                vec![first_v.clone(), rhs]
            }
            _ => vec![first_v.clone()],
        };
        if matches!(first_v, RVal::S4(_)) {
            if let Some(out) = self.try_dispatch_s4_direct(
                name,
                &dispatch_slice,
                args.to_vec(),
                Some(RVal::Builtin(name.to_owned())),
                env_id,
            )? {
                return Ok(Some(out));
            }
            if name == "as.numeric"
                && let Some(out) = self.try_dispatch_s4_direct(
                    "as.double",
                    &dispatch_slice,
                    args.to_vec(),
                    Some(RVal::Builtin(name.to_owned())),
                    env_id,
                )?
            {
                return Ok(Some(out));
            }
        }

        // 2. S3 method lookup (checking `as.double.<cls>` and `as.numeric.<cls>` for `as.numeric`)
        if let Some((mname, mfn, rem)) = self
            .find_s3_op_or_group(s3_gen, None, first_v, env_id)
            .or_else(|| {
                (name == "as.numeric")
                    .then(|| self.find_s3_op_or_group("as.numeric", None, first_v, env_id))
                    .flatten()
            })
        {
            let ctx = S3ActiveContext {
                generic: s3_gen.to_owned(),
                method_name: mname,
                remaining_classes: rem,
                forwarded_args: args.to_vec(),
                search_env: env_id,
            };
            return Ok(Some(self.invoke_s3_method_with_ctx(mfn, ctx)?));
        }

        // 3. S3-in-S4 (`setOldClass`) fallback on S4 generic table
        if !matches!(first_v, RVal::S4(_))
            && let Some(out) = self.try_dispatch_s4_direct(
                name,
                &dispatch_slice,
                args.to_vec(),
                Some(RVal::Builtin(name.to_owned())),
                env_id,
            )?
        {
            return Ok(Some(out));
        }

        // 4. Classed `sort(x)` without `sort.<cls>`: R's `sort.default` orders via `xtfrm(x)` and subsets `x[ix]`!
        if name == "sort" && self.has_custom_xtfrm_or_subset(first_v, env_id) {
            return Ok(Some(self.eval_sort_classed_via_xtfrm(args, env_id)?));
        }

        Ok(None)
    }

    /// Returns `true` when classed object `x` defines a custom `xtfrm` (S3 or S4) method.
    ///
    /// # Arguments
    /// * `x` - Classed [`RVal`].
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// `true` when `sort(x)` should sort via `xtfrm(x)`.
    fn has_custom_xtfrm_or_subset(&mut self, x: &RVal, env_id: u32) -> bool {
        if self.has_s4_method_for_receiver("xtfrm", x) {
            return true;
        }
        self.find_s3_op_or_group("xtfrm", None, x, env_id).is_some()
    }

    /// Implements R's `sort.default` fallback for classed objects using `order(xtfrm(x))` and `x[ix]`.
    ///
    /// # Arguments
    /// * `args` - `sort(x, decreasing = FALSE, ...)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Sorted classed [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates errors from `xtfrm`, `order`, or `[`.
    pub fn eval_sort_classed_via_xtfrm(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0)
            .cloned()
            .unwrap_or(RVal::Null);
        let decreasing = Self::arg_by_tag_or_pos(args, "decreasing", 1)
            .filter(|v| !matches!(v, RVal::MissingArg))
            .map(|v| self.eval_scalar_cond(v))
            .transpose()?
            .unwrap_or(false);
        let xtf = self
            .call_builtin("xtfrm", vec![(None, x.clone())], env_id)?
            .value;
        let mut ord_args = vec![
            (None, xtf),
            (Some("decreasing".to_owned()), RVal::scalar_bool(decreasing)),
        ];
        if let Some(na_last) = Self::arg_by_tag_or_pos(args, "na.last", usize::MAX) {
            ord_args.push((Some("na.last".to_owned()), na_last.clone()));
        } else {
            ord_args.push((Some("na.last".to_owned()), RVal::scalar_lgl(RLogical::Na)));
        }
        let ix = self.call_builtin("order", ord_args, env_id)?.value;
        self.call_builtin("[", vec![(None, x), (None, ix)], env_id)
    }

    /// Dispatches `cbind(...)` / `rbind(...)` across S4 and S3 classed arguments per R's variadic
    /// internal generic rules.
    ///
    /// # Arguments
    /// * `name` - `"cbind"` or `"rbind"`.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// `Ok(Some(EvalOutput))` if an S4 or unanimous S3 method handled the call, else `Ok(None)`.
    ///
    /// # Errors
    /// Propagates errors from the dispatched method or warning handler.
    pub fn try_dispatch_cbind_rbind(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult<Option<EvalOutput>> {
        if self.builtin_s3_generic_stack.last().map(String::as_str) == Some(name) {
            return Ok(None);
        }
        let data_args: Vec<&RVal> = args
            .iter()
            .filter(|(t, _)| t.as_deref() != Some("deparse.level"))
            .map(|(_, v)| v)
            .collect();
        if !data_args.iter().any(|v| self.val_is_object(v)) {
            return Ok(None);
        }
        if data_args.iter().any(|v| matches!(v, RVal::S4(_))) {
            let first_two: Vec<RVal> = data_args.iter().take(2).map(|&v| v.clone()).collect();
            if let Some(out) = self.try_dispatch_s4_direct(
                name,
                &first_two,
                args.to_vec(),
                Some(RVal::Builtin(name.to_owned())),
                env_id,
            )? {
                return Ok(Some(out));
            }
        }
        let mut chosen: Option<(String, RVal, Vec<String>)> = None;
        for &arg_v in &data_args {
            if !self.val_is_object(arg_v) || matches!(arg_v, RVal::S4(_)) {
                continue;
            }
            if let Some(hit) = self.find_s3_op_or_group(name, None, arg_v, env_id) {
                if let Some(ref cur) = chosen {
                    if cur.0 != hit.0 {
                        self.signal_warning(
                            &format!(
                                "Incompatible methods (\"{}\", \"{}\") for \"{name}\"",
                                cur.0, hit.0
                            ),
                            env_id,
                        )?;
                        return Ok(None);
                    }
                } else {
                    chosen = Some(hit);
                }
            }
        }
        if let Some((mname, mfn, rem)) = chosen {
            // Preserve built-in `cbind.data.frame` / `rbind.data.frame` direct handling when selected
            if matches!(
                mfn,
                RVal::Builtin(ref b) if b == "cbind.data.frame" || b == "rbind.data.frame"
            ) {
                return Ok(None);
            }
            let ctx = S3ActiveContext {
                generic: name.to_owned(),
                method_name: mname,
                remaining_classes: rem,
                forwarded_args: args.to_vec(),
                search_env: env_id,
            };
            return Ok(Some(self.invoke_s3_method_with_ctx(mfn, ctx)?));
        }
        Ok(None)
    }

    /// Evaluates `length(x) <- value` (`length<-` structural replacement primitive).
    ///
    /// # Arguments
    /// * `args` - `[x, value]`.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// Resized [`EvalOutput`] (invisible).
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] on invalid or negative target length or non-vector receiver.
    pub fn eval_length_assign(
        &mut self,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        let mut iter = args.into_iter();
        let mut x = iter.next().map_or(RVal::Null, |(_, v)| v);
        let val = iter.next_back().map_or(RVal::Null, |(_, v)| v);
        let mut warns = Vec::new();
        let dbls = to_dbl_vec(&val, &mut warns)?;
        self.flush_warnings(warns, env_id)?;
        let [d0] = dbls.as_slice() else {
            return Err(rt_err("invalid 'value' in 'length<-'").into());
        };
        if d0.is_na_or_nan() || d0.is_infinite() || d0.to_f64() < 0.0 {
            return Err(rt_err("vector size cannot be NA/NaN or negative").into());
        }
        let target_len = parse_nonneg_u64_len(&val)
            .ok()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| rt_err("vector size is too large"))?;

        if matches!(x, RVal::Null) && target_len == 0 {
            return Ok(EvalOutput::invis(RVal::Null));
        }
        if let RVal::List(rc) = &mut x {
            if Rc::strong_count(rc) > 1 {
                self.cow_copies = self.cow_copies.saturating_add(1);
            }
            let lb = Rc::make_mut(rc);
            let old_len = lb.elems.len();
            lb.elems.resize(target_len, RVal::Null);
            lb.attrs.dim = None;
            lb.attrs.dimnames = None;
            if let Some(ref mut nms) = lb.attrs.names {
                let pad = (target_len > old_len).then(String::new);
                nms.resize(target_len, pad);
            }
        } else {
            let vb = x
                .make_atomic_mut(&mut self.cow_copies)
                .map_err(|_| rt_err("invalid first argument to 'length<-'"))?;
            let old_len = vb.storage.len();
            match &mut vb.storage {
                AtomicStorage::Raw(v) => v.resize(target_len, 0),
                AtomicStorage::Logical(v) => v.resize(target_len, RLogical::Na),
                AtomicStorage::Integer(v) => v.resize(target_len, RInteger::NA),
                AtomicStorage::Double(v) => v.resize(target_len, RDouble::NA),
                AtomicStorage::Complex(v) => v.resize(target_len, RComplex::NA),
                AtomicStorage::Character(v) => v.resize(target_len, None),
            }
            vb.attrs.dim = None;
            vb.attrs.dimnames = None;
            if let Some(ref mut nms) = vb.attrs.names {
                let pad = (target_len > old_len).then(String::new);
                nms.resize(target_len, pad);
            }
        }
        Ok(EvalOutput::invis(x))
    }

    /// Evaluates `is.na(x) <- value` (`is.na<-` structural replacement primitive).
    ///
    /// # Arguments
    /// * `args` - `[x, value]` where `value` is a logical mask, 1-based integer index vector, or character name vector.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// Updated [`EvalOutput`] (invisible).
    ///
    /// # Errors
    /// Propagates out-of-bounds, unknown name, or non-vector errors.
    pub fn eval_is_na_assign(
        &mut self,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        let mut iter = args.into_iter();
        let mut x = iter.next().map_or(RVal::Null, |(_, v)| v);
        let val = iter.next_back().map_or(RVal::Null, |(_, v)| v);
        if matches!(x, RVal::Null) {
            return Ok(EvalOutput::invis(RVal::Null));
        }

        let x_len = usize::try_from(x.r_len_u64()).unwrap_or(0);
        let mut target_indices: Vec<usize> = Vec::new();
        match val.typeof_str() {
            "logical" => {
                let lv = to_lgl_vec(&val).unwrap_or_default();
                if !lv.is_empty() && x_len > 0 {
                    for i in 0..x_len {
                        let flag = lv
                            .get(i.checked_rem(lv.len()).unwrap_or(0))
                            .copied()
                            .unwrap_or(RLogical::False);
                        if flag == RLogical::True {
                            target_indices.push(i);
                        }
                    }
                }
            }
            "character" => {
                let keys = to_chr_vec(&val).unwrap_or_default();
                let names_opt = x.attrs().and_then(|a| a.names.clone());
                for k_opt in keys {
                    if let Some(k) = k_opt
                        && let Some(ref nms) = names_opt
                        && let Some(pos) = nms.iter().position(|n| n.as_deref() == Some(k.as_str()))
                    {
                        target_indices.push(pos);
                    }
                }
            }
            _ => {
                let mut warns = Vec::new();
                let iv = to_int_vec(&val, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                for item in iv {
                    if let Some(idx1) = item.to_finite_i32()
                        && let Ok(u1) = usize::try_from(idx1)
                        && u1 >= 1
                        && u1 <= x_len
                    {
                        target_indices.push(u1.saturating_sub(1));
                    }
                }
            }
        }

        if let RVal::List(rc) = &mut x {
            if Rc::strong_count(rc) > 1 {
                self.cow_copies = self.cow_copies.saturating_add(1);
            }
            let lb = Rc::make_mut(rc);
            for idx in target_indices {
                let _ = lb
                    .elems
                    .get_mut(idx)
                    .map(|s| *s = RVal::scalar_lgl(RLogical::Na));
            }
        } else {
            let vb = x
                .make_atomic_mut(&mut self.cow_copies)
                .map_err(|_| rt_err("is.na() applied to non-(list or vector)"))?;
            for idx in target_indices {
                match &mut vb.storage {
                    AtomicStorage::Logical(v) => {
                        let _ = v.get_mut(idx).map(|s| *s = RLogical::Na);
                    }
                    AtomicStorage::Integer(v) => {
                        let _ = v.get_mut(idx).map(|s| *s = RInteger::NA);
                    }
                    AtomicStorage::Double(v) => {
                        let _ = v.get_mut(idx).map(|s| *s = RDouble::NA);
                    }
                    AtomicStorage::Complex(v) => {
                        let _ = v.get_mut(idx).map(|s| *s = RComplex::NA);
                    }
                    AtomicStorage::Character(v) => {
                        let _ = v.get_mut(idx).map(|s| *s = None);
                    }
                    AtomicStorage::Raw(_) => {
                        return Err(rt_err("is.na<- not supported on raw vectors").into());
                    }
                }
            }
        }
        Ok(EvalOutput::invis(x))
    }

    /// Evaluates `xtfrm(x)` and `xtfrm.default(x)` producing a numeric/integer ranking vector
    /// preserving `order(xtfrm(x)) == order(x)` and `NA` positions.
    ///
    /// # Arguments
    /// * `args` - `[x]`.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// Numeric or integer rank [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] when `x` cannot be ordered (`cannot xtfrm data frames`, etc.).
    #[allow(clippy::too_many_lines)]
    pub fn eval_xtfrm_default(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let _ = env_id;
        let x = args.first().map_or(&RVal::Null, |(_, v)| v);
        if crate::dataframe::is_data_frame(x) {
            return Err(rt_err("cannot xtfrm data frames").into());
        }
        if matches!(x, RVal::Null) {
            return Ok(EvalOutput::vis(RVal::int_vec(Vec::new())));
        }
        // Unclassed numeric/integer/logical vectors (and factor/Date/POSIXct underlying storage!)
        match x.typeof_str() {
            "integer" | "logical" => {
                let mut warns = Vec::new();
                let ints = to_int_vec(x, &mut warns).unwrap_or_default();
                return Ok(EvalOutput::vis(RVal::int_vec(ints)));
            }
            "double" => {
                let mut warns = Vec::new();
                let dbls = to_dbl_vec(x, &mut warns).unwrap_or_default();
                return Ok(EvalOutput::vis(RVal::dbl_vec(dbls)));
            }
            "character" | "raw" | "complex" => {
                let mut warns = Vec::new();
                let n = usize::try_from(x.r_len_u64()).unwrap_or(0);
                let ord_rval = self
                    .eval_order_builtin(
                        &[
                            (None, x.clone()),
                            (Some("na.last".to_owned()), RVal::scalar_bool(true)),
                        ],
                        &mut warns,
                    )
                    .unwrap_or(RVal::Null);
                let ord = to_int_vec(&ord_rval, &mut warns).unwrap_or_default();
                let is_na_mask: Vec<bool> = match x.typeof_str() {
                    "character" => to_chr_vec(x)
                        .unwrap_or_default()
                        .into_iter()
                        .map(|s| s.is_none())
                        .collect(),
                    "complex" => to_cplx_vec(x, &mut Vec::new())
                        .unwrap_or_default()
                        .into_iter()
                        .map(RComplex::is_na)
                        .collect(),
                    _ => vec![false; n],
                };
                // Compute dense rank with ties receiving equal rank and NAs receiving NA_integer_!
                let mut ranks = vec![RInteger::NA; n];
                let mut cur_rank: i32 = 0;
                let mut prev_pos: Option<usize> = None;
                let strs_opt = (x.typeof_str() == "character")
                    .then(|| to_chr_vec(x).ok())
                    .flatten();
                for r_idx1 in ord {
                    let pos0 =
                        usize::try_from(r_idx1.to_finite_i32().unwrap_or(1).saturating_sub(1))
                            .unwrap_or(0);
                    if is_na_mask.get(pos0).copied().unwrap_or(false) {
                        continue;
                    }
                    let same_as_prev = prev_pos.is_some_and(|pp| {
                        strs_opt.as_ref().map_or_else(
                            || {
                                let mut w = Vec::new();
                                eval_subset_single(
                                    x,
                                    &[RVal::scalar_int(
                                        RInteger::from_finite_i32(
                                            i32::try_from(pp.saturating_add(1)).unwrap_or(1),
                                        )
                                        .unwrap_or(RInteger::ONE),
                                    )],
                                    true,
                                    &mut w,
                                )
                                .ok()
                                    == eval_subset_single(
                                        x,
                                        &[RVal::scalar_int(
                                            RInteger::from_finite_i32(
                                                i32::try_from(pos0.saturating_add(1)).unwrap_or(1),
                                            )
                                            .unwrap_or(RInteger::ONE),
                                        )],
                                        true,
                                        &mut w,
                                    )
                                    .ok()
                            },
                            |sv| sv.get(pp) == sv.get(pos0),
                        )
                    });
                    if !same_as_prev {
                        cur_rank = cur_rank.saturating_add(1);
                    }
                    prev_pos = Some(pos0);
                    let rank_int = RInteger::from_finite_i32(cur_rank).unwrap_or(RInteger::NA);
                    let _ = ranks.get_mut(pos0).map(|slot| *slot = rank_int);
                }
                return Ok(EvalOutput::vis(RVal::int_vec(ranks)));
            }
            _ => {}
        }
        Err(rt_err("cannot xtfrm this object").into())
    }

    /// Dispatches all `methods::` S4 Meta-Object Protocol and `setRefClass` builtins (`10.1` & `10.2`).
    ///
    /// # Arguments
    /// * `name` - Builtin function name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// Builtin [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates S4 class, coercion, method dispatch, validity, or `ReferenceClasses` errors.
    #[allow(clippy::too_many_lines)]
    pub fn eval_s4_mop_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        match name {
            "registerS3method" => {
                let gen_name = Self::arg_by_tag_or_pos(&args, "genname", 0)
                    .and_then(|v| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .ok_or_else(|| rt_err("invalid 'genname'"))?;
                let cls = Self::arg_by_tag_or_pos(&args, "class", 1)
                    .and_then(|v| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .ok_or_else(|| rt_err("invalid 'class'"))?;
                let method = Self::arg_by_tag_or_pos(&args, "method", 2)
                    .cloned()
                    .ok_or_else(|| rt_err("missing 'method'"))?;
                let fn_v = self.resolve_fun_arg(method, env_id)?;
                self.s3_registry.insert((gen_name, cls), fn_v);
                self.s3_dispatch_epoch.bump();
                Ok(EvalOutput::invis(RVal::Null))
            }
            "setClass" => self.eval_set_class(&args, env_id),
            "setClassUnion" => self.eval_set_class_union(&args),
            "isVirtualClass" => {
                let cname = Self::extract_class_name_arg(
                    Self::arg_by_tag_or_pos(&args, "Class", 0).unwrap_or(&RVal::Null),
                )?;
                Ok(EvalOutput::vis(RVal::scalar_bool(
                    self.is_s4_virtual_class(&cname),
                )))
            }
            "prototype" => Ok(EvalOutput::vis(Self::build_prototype_list(&args))),
            "setValidity" => self.eval_set_validity(&args, env_id),
            "validObject" => {
                let obj = Self::arg_by_tag_or_pos(&args, "object", 0).unwrap_or(&RVal::Null);
                let test_only = Self::arg_by_tag_or_pos(&args, "test", 1)
                    .map(|v| self.eval_scalar_cond(v))
                    .transpose()?
                    .unwrap_or(false);
                let complete = Self::arg_by_tag_or_pos(&args, "complete", 2)
                    .map(|v| self.eval_scalar_cond(v))
                    .transpose()?
                    .unwrap_or(false);
                let res = self.run_valid_object(obj, test_only, complete, env_id)?;
                Ok(EvalOutput::vis(res))
            }
            "initialize" => {
                let obj = Self::arg_by_tag_or_pos(&args, ".Object", 0)
                    .cloned()
                    .ok_or_else(|| rt_err("missing '.Object' in initialize()"))?;
                let mut rest = Vec::new();
                for (idx, (t, v)) in args.into_iter().enumerate() {
                    if t.as_deref() == Some(".Object") || (idx == 0 && t.is_none()) {
                        continue;
                    }
                    rest.push((t, v));
                }
                let built = self.default_s4_initialize(obj, rest, env_id)?;
                Ok(EvalOutput::vis(built))
            }
            "setGeneric" => self.eval_set_generic(&args, env_id),
            "standardGeneric" => {
                let gname = args
                    .first()
                    .and_then(|(_, v)| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .ok_or_else(|| rt_err("missing generic name"))?;
                self.dispatch_s4_standard_generic_full(&gname, env_id)
            }
            "signature" => {
                let mut warns = Vec::new();
                combine_c(&args, &mut warns)
                    .map_err(EvalFlow::from)
                    .and_then(|res| {
                        self.flush_warnings(warns, env_id)
                            .map(|()| EvalOutput::vis(res))
                    })
            }
            "setMethod" => self.eval_set_method(&args, false, env_id),
            "setReplaceMethod" => self.eval_set_method(&args, true, env_id),
            "callNextMethod" => self.eval_call_next_method(&args, env_id),
            "callGeneric" => self.eval_call_generic(&args, env_id),
            "new" => {
                let cname =
                    Self::extract_req_class_name(&args, "Class", 0, "missing 'Class' in new()")?;
                let mut extra_args = Vec::new();
                for (idx, (t, v)) in args.into_iter().enumerate() {
                    if t.as_deref() == Some("Class") || (idx == 0 && t.is_none()) {
                        continue;
                    }
                    extra_args.push((t, v));
                }
                let inst = self.eval_new_s4_or_ref(&cname, extra_args, env_id)?;
                Ok(EvalOutput::vis(inst))
            }
            "slot" => {
                let obj = Self::arg_by_tag_or_pos(&args, "object", 0).unwrap_or(&RVal::Null);
                let sname = Self::arg_by_tag_or_pos(&args, "name", 1)
                    .and_then(|v| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .unwrap_or_default();
                let RVal::S4(s4) = obj else {
                    return Err(rt_err("object is not S4").into());
                };
                let val = s4
                    .slots
                    .get(&sname)
                    .cloned()
                    .ok_or_else(|| rt_err(format!("no slot of name \"{sname}\"")))?;
                Ok(EvalOutput::vis(val))
            }
            "slotNames" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let cname = match x {
                    RVal::S4(s4) => Some(s4.class_name.clone()),
                    RVal::Atomic(_) | RVal::AltRep(_) if x.typeof_str() == "character" => {
                        to_chr_vec(x)
                            .ok()
                            .and_then(|v| v.first().cloned().flatten())
                    }
                    RVal::Null
                    | RVal::MissingArg
                    | RVal::Symbol(_)
                    | RVal::Atomic(_)
                    | RVal::CompactSeq(..)
                    | RVal::AltRep(_)
                    | RVal::List(_)
                    | RVal::Call(_)
                    | RVal::Closure(_)
                    | RVal::Builtin(_)
                    | RVal::Env(_)
                    | RVal::ExternalPtr(_)
                    | RVal::WeakRef(_) => None,
                };
                let names_vec: Vec<Option<String>> = cname
                    .and_then(|c| self.s4_all_slots(&c))
                    .map_or_default(|m| m.into_keys().map(Some).collect());
                Ok(EvalOutput::vis(RVal::chr_vec(names_vec)))
            }
            ".hasSlot" => {
                let obj = Self::arg_by_tag_or_pos(&args, "object", 0).unwrap_or(&RVal::Null);
                let sname = Self::arg_by_tag_or_pos(&args, "name", 1)
                    .and_then(|v| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .unwrap_or_default();
                let has = matches!(obj, RVal::S4(s4) if s4.slots.contains_key(&sname));
                Ok(EvalOutput::vis(RVal::scalar_bool(has)))
            }
            "isS4" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                Ok(EvalOutput::vis(RVal::scalar_bool(matches!(x, RVal::S4(_)))))
            }
            "is" => {
                let obj = Self::arg_by_tag_or_pos(&args, "object", 0).unwrap_or(&RVal::Null);
                let Some(cls2_v) = Self::arg_by_tag_or_pos(&args, "class2", 1)
                    .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
                else {
                    let classes = self.class_of(obj);
                    let primary = classes.first().map_or("ANY", String::as_str);
                    let all = self.s4_extends_chain(primary);
                    return Ok(EvalOutput::vis(RVal::chr_vec(
                        all.into_iter().map(Some).collect(),
                    )));
                };
                let cls2 = to_chr_vec(cls2_v)?
                    .first()
                    .cloned()
                    .flatten()
                    .unwrap_or_default();
                Ok(EvalOutput::vis(RVal::scalar_bool(
                    self.s4_value_matches_class(obj, &cls2),
                )))
            }
            "setAs" => self.eval_set_as(&args, env_id),
            "as" => self.eval_s4_as(&args, env_id),
            "as<-" => self.eval_s4_as_replace(&args, env_id),
            "canCoerce" => {
                let obj = Self::arg_by_tag_or_pos(&args, "object", 0).unwrap_or(&RVal::Null);
                let target = Self::extract_class_name_arg(
                    Self::arg_by_tag_or_pos(&args, "Class", 1).unwrap_or(&RVal::Null),
                )?;
                Ok(EvalOutput::vis(RVal::scalar_bool(
                    self.s4_can_coerce(obj, &target),
                )))
            }
            "extends" => self.eval_extends(&args),
            "selectMethod" | "findMethod" | "getMethod" | "hasMethod" | "existsMethod"
            | "showMethods" | "isGeneric" | "getGenerics" | "getClass" | "getClassDef"
            | "getClasses" | "removeClass" | "removeGeneric" | "removeMethod" => {
                self.eval_s4_introspection_builtin(name, &args)
            }
            "setOldClass" => self.eval_set_old_class(&args),
            "setRefClass" => self.eval_set_ref_class(&args, env_id),
            ".rook_refgen_op" => self.eval_refgen_op(&args, env_id),
            ".rook_refinst_op" => self.eval_refinst_op(&args, env_id),
            ".rook_ref_call_super" => self.eval_ref_call_super(&args, env_id),
            _ => {
                Err(rt_err("'callSuper' can only be called inside a ReferenceClass method").into())
            }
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
    /// Returns [`RookError::Runtime`](rook_error::RookError::Runtime) when missing, non-character, or empty.
    fn extract_req_class_name(
        args: &[(Option<String>, RVal)],
        tag: &str,
        pos: usize,
        missing_msg: &str,
    ) -> rook_error::RookResult<String> {
        Self::arg_by_tag_or_pos(args, tag, pos)
            .map_or_else(|| Err(rt_err(missing_msg)), Self::extract_class_name_arg)
    }

    /// Extracts a non-empty class name string from a character vector or `classRepresentation` S4 object.
    ///
    /// # Arguments
    /// * `val` - Class name or `classRepresentation` [`RVal`].
    ///
    /// # Returns
    /// Extracted class name string.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`](rook_error::RookError::Runtime) when `val` is missing or empty.
    fn extract_class_name_arg(val: &RVal) -> rook_error::RookResult<String> {
        if let RVal::S4(s4) = val
            && s4.class_name == "classRepresentation"
        {
            let cname_slot = s4.slots.get("className").unwrap_or(&RVal::Null);
            return Self::extract_class_name_arg(cname_slot);
        }
        to_chr_vec(val)?
            .first()
            .cloned()
            .flatten()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| rt_err("missing or empty class name"))
    }

    /// Wraps `prototype(...)` arguments into a named [`RVal::List`] tagged `"classPrototypeDef"`.
    ///
    /// # Arguments
    /// * `args` - `(optional_tag, RVal)` prototype initializers.
    ///
    /// # Returns
    /// Classed [`RVal::List`] storing prototype slot values.
    #[must_use]
    fn build_prototype_list(args: &[(Option<String>, RVal)]) -> RVal {
        let mut names = Vec::with_capacity(args.len());
        let mut elems = Vec::with_capacity(args.len());
        for (idx, (t, v)) in args.iter().enumerate() {
            let key = match t {
                Some(s) => s.clone(),
                None if idx == 0 => ".Data".to_owned(),
                None => String::new(),
            };
            names.push(Some(key));
            elems.push(v.clone());
        }
        RVal::List(Rc::new(ListBox {
            elems,
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names: Some(names),
                class: Some(vec!["classPrototypeDef".to_owned()]),
                ..RAttrs::default()
            },
        }))
    }

    /// Parses a `slots` or `representation` argument (`character` vector or `list`) into `(slot -> class)` pairs.
    ///
    /// # Arguments
    /// * `sv` - `slots` / `representation` [`RVal`].
    /// * `out_slots` - Destination slot map.
    /// * `out_contains` - Destination `contains` list (for unnamed superclasses inside `representation(...)`).
    ///
    /// # Returns
    /// `Ok(())` when parsed cleanly.
    ///
    /// # Errors
    /// Propagates non-character coercion errors.
    fn parse_set_class_slots(
        sv: &RVal,
        out_slots: &mut BTreeMap<String, String>,
        out_contains: &mut Vec<String>,
    ) -> FlowResult<()> {
        if let RVal::List(lb) = sv {
            let nms = lb.attrs.names.as_deref().unwrap_or(&[]);
            for (idx, elem) in lb.elems.iter().enumerate() {
                let ty = to_chr_vec(elem)?
                    .first()
                    .and_then(Option::as_deref)
                    .unwrap_or("ANY")
                    .to_owned();
                let nm = nms.get(idx).and_then(Option::as_deref).unwrap_or("");
                if nm.is_empty() {
                    out_contains.push(ty);
                } else {
                    out_slots.insert(nm.to_owned(), ty);
                }
            }
            return Ok(());
        }
        let stypes = to_chr_vec(sv)?;
        if let Some(snms) = sv.attrs().and_then(|a| a.names.as_ref()) {
            for (nm_opt, ty_opt) in snms.iter().zip(stypes) {
                let nm = nm_opt.as_deref().unwrap_or("");
                let ty = ty_opt.unwrap_or_else(|| "ANY".to_owned());
                if nm.is_empty() {
                    out_contains.push(ty);
                } else {
                    out_slots.insert(nm.to_owned(), ty);
                }
            }
        }
        Ok(())
    }

    /// Parses `prototype` (`list(...)` or `prototype(...)`) into `(slot_name -> RVal)` defaults.
    ///
    /// # Arguments
    /// * `pv` - Prototype [`RVal`].
    ///
    /// # Returns
    /// Parsed prototype map.
    #[must_use]
    fn parse_prototype_arg(pv: &RVal) -> BTreeMap<String, RVal> {
        let mut map = BTreeMap::new();
        if let RVal::List(lb) = pv {
            if let Some(nms) = &lb.attrs.names {
                for (nm_opt, val) in nms.iter().zip(&lb.elems) {
                    let nm = nm_opt.as_deref().unwrap_or("");
                    if !nm.is_empty() {
                        map.insert(nm.to_owned(), val.clone());
                    }
                }
            }
        } else if !matches!(pv, RVal::Null | RVal::MissingArg) {
            map.insert(".Data".to_owned(), pv.clone());
        }
        map
    }

    /// Evaluates `setClass(Class, representation, prototype, contains, validity, access, where, version, sealed, package, S3methods, slots)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// Invisible class name string [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing `Class`, sealed class redefinition, or malformed `slots`/`contains`/`validity` errors.
    fn eval_set_class(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let cname = Self::extract_req_class_name(args, "Class", 0, "missing 'Class'")?;
        if self.s4_classes.get(&cname).is_some_and(|d| d.sealed) {
            return Err(rt_err(format!(
                "class \"{cname}\" has a sealed definition and cannot be redefined"
            ))
            .into());
        }
        let mut slots = BTreeMap::new();
        let mut contains = Vec::new();
        let slots_arg = Self::arg_by_tag_or_pos(args, "slots", 1)
            .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null));
        let repr_arg = Self::arg_by_tag_or_pos(args, "representation", usize::MAX)
            .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null));
        if let Some(sv) = slots_arg {
            Self::parse_set_class_slots(sv, &mut slots, &mut contains)?;
        }
        if let Some(rv) = repr_arg {
            Self::parse_set_class_slots(rv, &mut slots, &mut contains)?;
        }
        let contains_arg = Self::arg_by_tag_or_pos(args, "contains", 2)
            .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null));
        if let Some(cv) = contains_arg {
            for item in to_chr_vec(cv)?.into_iter().flatten() {
                contains.push(item);
            }
        }
        let explicit_virtual = contains.iter().any(|c| c == "VIRTUAL");
        contains.retain(|c| c != "VIRTUAL");
        for sup in &contains {
            if is_base_data_slot_class(sup) && !slots.contains_key(".Data") {
                slots.insert(".Data".to_owned(), sup.clone());
            }
        }
        let is_virtual = explicit_virtual
            || (slots_arg.is_none() && repr_arg.is_none() && contains_arg.is_none());

        let prototype = Self::arg_by_tag_or_pos(args, "prototype", 3)
            .map_or_else(BTreeMap::new, Self::parse_prototype_arg);
        let validity = if let Some(vv) = Self::arg_by_tag_or_pos(args, "validity", 4)
            .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
        {
            Some(self.resolve_fun_arg(vv.clone(), env_id)?)
        } else {
            None
        };
        let sealed = Self::arg_by_tag_or_pos(args, "sealed", usize::MAX)
            .map(|v| self.eval_scalar_cond(v))
            .transpose()?
            .unwrap_or(false);

        self.s4_classes.insert(
            cname.clone(),
            S4ClassDef {
                name: cname.clone(),
                slots,
                contains,
                is_virtual,
                union_members: Vec::new(),
                prototype,
                validity,
                sealed,
                is_old_class: false,
            },
        );
        self.s4_dispatch_epoch.bump();
        Ok(EvalOutput::invis(RVal::scalar_str(cname)))
    }

    /// Evaluates `setClassUnion(name, members = character())`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    ///
    /// # Returns
    /// Invisible union class name [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing `name` or non-character `members` errors.
    fn eval_set_class_union(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let uname =
            Self::extract_req_class_name(args, "name", 0, "missing 'name' in setClassUnion")?;
        let members: Vec<String> = if let Some(mv) = Self::arg_by_tag_or_pos(args, "members", 1) {
            to_chr_vec(mv)?.into_iter().flatten().collect()
        } else {
            Vec::new()
        };
        for m in &members {
            if let Some(mdef) = self.s4_classes.get_mut(m)
                && !mdef.contains.iter().any(|c| c == &uname)
            {
                mdef.contains.push(uname.clone());
            }
        }
        self.s4_classes.insert(
            uname.clone(),
            S4ClassDef {
                name: uname.clone(),
                slots: BTreeMap::new(),
                contains: Vec::new(),
                is_virtual: true,
                union_members: members,
                prototype: BTreeMap::new(),
                validity: None,
                sealed: false,
                is_old_class: false,
            },
        );
        self.s4_dispatch_epoch.bump();
        Ok(EvalOutput::invis(RVal::scalar_str(uname)))
    }

    /// Evaluates `setValidity(Class, method)`.
    ///
    /// # Arguments
    /// * `args` - `[Class, method]`.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// Invisible class name [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] if `Class` is undefined or `method` is neither `NULL` nor callable.
    fn eval_set_validity(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let cname =
            Self::extract_req_class_name(args, "Class", 0, "missing 'Class' in setValidity")?;
        let method_arg = Self::arg_by_tag_or_pos(args, "method", 1)
            .cloned()
            .ok_or_else(|| rt_err("missing 'method' in setValidity"))?;
        let validity_fn = if matches!(method_arg, RVal::Null) {
            None
        } else {
            Some(self.resolve_fun_arg(method_arg, env_id)?)
        };
        let Some(def) = self.s4_classes.get_mut(&cname) else {
            return Err(rt_err(format!("'{cname}' is not a defined class")).into());
        };
        def.validity = validity_fn;
        self.s4_dispatch_epoch.bump();
        Ok(EvalOutput::invis(RVal::scalar_str(cname)))
    }

    /// Evaluates `setGeneric(name, def, ...)` registering or promoting an S4 generic function.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// Visible generic name string [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] if `name` is missing or neither `def` nor an existing function is found.
    fn eval_set_generic(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let gname = Self::arg_by_tag_or_pos(args, "name", 0)
            .and_then(|v| to_chr_vec(v).ok())
            .and_then(|v| v.first().cloned().flatten())
            .ok_or_else(|| rt_err("missing 'name' in setGeneric"))?;
        let explicit_def = Self::arg_by_tag_or_pos(args, "def", 1)
            .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
            .cloned();
        let existing_fn = self.lookup_callable_opt(env_id, &gname);
        let (def_fn, default_fn) = if let Some(d) = explicit_def {
            (d, None)
        } else if let Some(ex) = existing_fn {
            let params = infer_promoted_s4_params(&gname, &ex);
            let synth = self.make_standard_generic_closure(&gname, &params, Self::GLOBAL_ENV);
            (synth, Some(ex))
        } else {
            return Err(rt_err("missing 'def' in setGeneric").into());
        };
        let param_names = if let RVal::Closure(ref cl) = def_fn {
            cl.params
                .iter()
                .filter(|p| !p.is_dots)
                .map(|p| p.name.clone())
                .collect()
        } else {
            infer_promoted_s4_params(&gname, &def_fn)
        };
        let preserved_methods = self
            .s4_generics
            .get(&gname)
            .map_or_default(|g| g.methods.clone());
        self.s4_generics.insert(
            gname.clone(),
            S4GenericDef {
                param_names,
                methods: preserved_methods,
                default_fn,
            },
        );
        self.s4_dispatch_epoch.bump();
        self.set_var(Self::GLOBAL_ENV, gname.clone(), def_fn);
        // CRITICAL: `setGeneric` returns `name` VISIBLY (`10_oop/06:27`)!
        Ok(EvalOutput::vis(RVal::scalar_str(gname)))
    }

    /// Synthesizes a `function(p1, p2, ...) standardGeneric("<gname>")` closure.
    ///
    /// # Arguments
    /// * `gname` - Generic name.
    /// * `param_names` - Ordered formal parameter names.
    /// * `defining_env` - Enclosing environment id.
    ///
    /// # Returns
    /// [`RVal::Closure`] invoking `standardGeneric(gname)`.
    pub fn make_standard_generic_closure(
        &mut self,
        gname: &str,
        param_names: &[String],
        defining_env: u32,
    ) -> RVal {
        let mut params: Vec<FormalSpec> = param_names
            .iter()
            .map(|p| FormalSpec {
                name: p.clone(),
                default_expr: None,
                is_dots: false,
            })
            .collect();
        params.push(FormalSpec {
            name: "...".to_owned(),
            default_expr: None,
            is_dots: true,
        });
        let body = RVal::Call(Rc::new(LangCall {
            head: RVal::Symbol("standardGeneric".to_owned()),
            args: vec![(None, RVal::scalar_str(gname.to_owned()))],
            attrs: RAttrs::default(),
        }));
        let cid = self.fresh_id();
        RVal::Closure(Rc::new(ClosureVal::new(
            cid,
            params,
            body,
            defining_env,
            self.base_guard_epoch,
        )))
    }

    /// Evaluates `setMethod(f, signature, definition)` and `setReplaceMethod(f, signature, definition)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `is_replace` - `true` for `setReplaceMethod` (appending `"<-"` to `f`).
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// Invisible generic name [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] on missing `f`, `signature`, `definition`, or nonexistent generic.
    fn eval_set_method(
        &mut self,
        args: &[(Option<String>, RVal)],
        is_replace: bool,
        env_id: u32,
    ) -> FlowResult {
        let raw_f = Self::arg_by_tag_or_pos(args, "f", 0)
            .and_then(|v| to_chr_vec(v).ok())
            .and_then(|v| v.first().cloned().flatten())
            .ok_or_else(|| rt_err("missing 'f' in setMethod"))?;
        let fname = if is_replace && !raw_f.ends_with("<-") {
            format!("{raw_f}<-")
        } else {
            raw_f
        };
        let sig_val = if is_replace
            && args.len() == 2
            && Self::arg_by_tag_or_pos(args, "signature", usize::MAX).is_none()
        {
            &RVal::chr_vec(vec![Some("ANY".to_owned())])
        } else {
            Self::arg_by_tag_or_pos(args, "signature", 1)
                .ok_or_else(|| rt_err("missing 'signature'"))?
        };
        let def_pos = if is_replace
            && args.len() == 2
            && Self::arg_by_tag_or_pos(args, "signature", usize::MAX).is_none()
        {
            1
        } else {
            2
        };
        let def_raw = Self::arg_by_tag_or_pos(args, "definition", def_pos)
            .cloned()
            .ok_or_else(|| rt_err("missing 'definition'"))?;
        let def_fn = self.resolve_fun_arg(def_raw, env_id)?;

        // Auto-promote existing functions, replacement setters, or standard S4 generics (`show`, `initialize`, `$`, `@`, group generics)
        if !self.s4_generics.contains_key(&fname) {
            let existing_fn = self.lookup_callable_opt(env_id, &fname);
            let is_special_op = matches!(fname.as_str(), "$" | "@");
            let is_std_s4 = matches!(fname.as_str(), "initialize" | "show")
                || is_special_op
                || S4GroupKind::from_group_name(&fname).is_some()
                || is_replace;
            if existing_fn.is_none() && !is_std_s4 {
                return Err(rt_err(format!("no generic function '{fname}' found")).into());
            }
            let param_names =
                infer_promoted_s4_params(&fname, existing_fn.as_ref().unwrap_or(&def_fn));
            let is_base_prim = matches!(existing_fn, Some(RVal::Builtin(_))) || is_special_op;
            if !is_base_prim && S4GroupKind::from_group_name(&fname).is_none() {
                let synth =
                    self.make_standard_generic_closure(&fname, &param_names, Self::GLOBAL_ENV);
                self.set_var(Self::GLOBAL_ENV, fname.clone(), synth);
            }
            self.s4_generics.insert(
                fname.clone(),
                S4GenericDef {
                    param_names,
                    methods: Vec::new(),
                    default_fn: existing_fn,
                },
            );
        }

        let sig_vec: Vec<String> = to_chr_vec(sig_val)?.into_iter().flatten().collect();
        let _ = self.s4_generics.get_mut(&fname).map(|gen_def| {
            let ordered_sig = Self::normalize_s4_signature(sig_val, &sig_vec, &gen_def.param_names);
            if let Some(existing) = gen_def
                .methods
                .iter_mut()
                .find(|m| m.signature == ordered_sig)
            {
                existing.method_fn = def_fn;
            } else {
                gen_def.methods.push(S4MethodDef {
                    signature: ordered_sig,
                    method_fn: def_fn,
                });
            }
        });
        self.s4_dispatch_epoch.bump();
        Ok(EvalOutput::invis(RVal::scalar_str(fname)))
    }

    /// Aligns and pads a raw `signature` vector with `"ANY"` to match `param_names.len()`.
    ///
    /// # Arguments
    /// * `sig_val` - Raw `signature` [`RVal`] (inspecting optional `names`).
    /// * `sig_vec` - Flattened signature class strings.
    /// * `param_names` - Target generic formal parameter names.
    ///
    /// # Returns
    /// Normalized signature vector of length `param_names.len()`.
    #[must_use]
    pub fn normalize_s4_signature(
        sig_val: &RVal,
        sig_vec: &[String],
        param_names: &[String],
    ) -> Vec<String> {
        if param_names.is_empty() {
            return sig_vec.to_vec();
        }
        if let Some(sig_nms) = sig_val.attrs().and_then(|a| a.names.as_ref())
            && sig_nms
                .iter()
                .any(|n| n.as_deref().is_some_and(|s| !s.is_empty()))
        {
            return param_names
                .iter()
                .map(|pname| {
                    sig_nms
                        .iter()
                        .position(|n| n.as_deref() == Some(pname.as_str()))
                        .and_then(|pos| sig_vec.get(pos).cloned())
                        .unwrap_or_else(|| "ANY".to_owned())
                })
                .collect();
        }
        let mut padded: Vec<String> = sig_vec.iter().take(param_names.len()).cloned().collect();
        while padded.len() < param_names.len() {
            padded.push("ANY".to_owned());
        }
        padded
    }

    /// Resolves 0-argument forwarded arguments for `callNextMethod()` and `callGeneric()`
    /// from the active S4 method frame `method_env`.
    ///
    /// # Arguments
    /// * `cur_ctx` - Active [`S4ActiveContext`].
    /// * `method_env` - Active S4 method frame environment id.
    ///
    /// # Returns
    /// Updated `(optional_tag, RVal)` argument vector reflecting any mutated formal bindings.
    fn resolve_active_s4_forwarded_args(
        &mut self,
        cur_ctx: &S4ActiveContext,
        method_env: u32,
    ) -> Vec<(Option<String>, RVal)> {
        let mut updated = cur_ctx.forwarded_args.clone();
        for (pos, (tag_opt, slot_val)) in updated.iter_mut().enumerate() {
            let resolved_name = tag_opt
                .as_deref()
                .or_else(|| cur_ctx.param_names.get(pos).map(String::as_str));
            if let Some(pname) = resolved_name
                && let Ok(cur_v) = self.lookup_var(method_env, pname, false)
            {
                *slot_val = cur_v;
            }
        }
        updated
    }

    /// Evaluates `callNextMethod(...)` inside an active S4 method frame, preserving `.target`
    /// and advancing `.defined` and `.nextMethod` along `remaining_chain`.
    ///
    /// # Arguments
    /// * `args` - Optional explicit override arguments passed to `callNextMethod`.
    /// * `method_env` - Active S4 method environment id.
    ///
    /// # Returns
    /// Next S4 method [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] when called outside an S4 method or when no next method exists.
    fn eval_call_next_method(
        &mut self,
        args: &[(Option<String>, RVal)],
        method_env: u32,
    ) -> FlowResult {
        let Some(cur_ctx) = self.call_stack.iter().rev().find_map(|f| f.s4_ctx.clone()) else {
            return Err(rt_err("callNextMethod() called outside an S4 method").into());
        };
        let Some((next_sig, next_fn)) = cur_ctx.remaining_chain.first().cloned() else {
            return Err(rt_err("callNextMethod() called, but there is no next method").into());
        };
        let forwarded_args = if args.is_empty() {
            self.resolve_active_s4_forwarded_args(&cur_ctx, method_env)
        } else {
            args.to_vec()
        };
        let tail = cur_ctx
            .remaining_chain
            .get(1..)
            .unwrap_or_default()
            .to_vec();
        let next_ctx = S4ActiveContext {
            generic: cur_ctx.generic,
            param_names: cur_ctx.param_names,
            defined_sig: next_sig,
            target_sig: cur_ctx.target_sig,
            remaining_chain: tail,
            forwarded_args,
            search_env: cur_ctx.search_env,
        };
        self.invoke_s4_method_with_ctx(next_fn, next_ctx)
    }

    /// Evaluates `callGeneric(...)` inside an active S4 (group) method frame, invoking `.Generic`.
    ///
    /// # Arguments
    /// * `args` - Explicit arguments (or empty to forward the active S4 method's arguments).
    /// * `env_id` - Active S4 method environment id.
    ///
    /// # Returns
    /// Dispatched `.Generic` [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] when called outside an S4 method or if `.Generic` fails.
    fn eval_call_generic(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let Some(cur_ctx) = self.call_stack.iter().rev().find_map(|f| f.s4_ctx.clone()) else {
            return Err(rt_err("'callGeneric' must be called from within an S4 method").into());
        };
        let call_args = if args.is_empty() {
            self.resolve_active_s4_forwarded_args(&cur_ctx, env_id)
        } else {
            args.to_vec()
        };
        if cur_ctx.generic == "$" {
            let base = call_args.first().map_or(RVal::Null, |(_, v)| v.clone());
            let fname = call_args
                .get(1)
                .and_then(|(_, v)| to_chr_vec(v).ok())
                .and_then(|v| v.first().cloned().flatten())
                .unwrap_or_default();
            return self.eval_fast_dollar(base, &fname, env_id);
        }
        let callee = self
            .lookup_callable_opt(env_id, &cur_ctx.generic)
            .unwrap_or(RVal::Builtin(cur_ctx.generic));
        self.invoke_evaluated_callable(callee, call_args, env_id)
    }

    /// Evaluates `setAs(from, to, def, replace = NULL)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// Invisible `to` class name [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing `from`, `to`, or `def` errors.
    fn eval_set_as(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let from_cls = Self::extract_req_class_name(args, "from", 0, "missing 'from' in setAs")?;
        let to_cls = Self::extract_req_class_name(args, "to", 1, "missing 'to' in setAs")?;
        let def_raw = Self::arg_by_tag_or_pos(args, "def", 2)
            .cloned()
            .ok_or_else(|| rt_err("missing 'def' in setAs"))?;
        let def_fn = self.resolve_fun_arg(def_raw, env_id)?;
        let replace_fn = if let Some(rep_raw) = Self::arg_by_tag_or_pos(args, "replace", 3)
            .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
        {
            Some(self.resolve_fun_arg(rep_raw.clone(), env_id)?)
        } else {
            None
        };
        self.s4_coercions.insert(
            (from_cls, to_cls.clone()),
            S4CoerceDef { def_fn, replace_fn },
        );
        self.s4_dispatch_epoch.bump();
        Ok(EvalOutput::invis(RVal::scalar_str(to_cls)))
    }

    /// Evaluates `canCoerce(object, Class)`.
    ///
    /// # Arguments
    /// * `obj` - Candidate source [`RVal`].
    /// * `target` - Target class name.
    ///
    /// # Returns
    /// `true` when `as(obj, target)` has a valid coercion path.
    #[must_use]
    pub fn s4_can_coerce(&self, obj: &RVal, target: &str) -> bool {
        if self.s4_value_matches_class(obj, target) {
            return true;
        }
        for cls in self.class_of(obj) {
            for anc in self.s4_extends_chain(&cls) {
                if self
                    .s4_coercions
                    .contains_key(&(anc.clone(), target.to_owned()))
                {
                    return true;
                }
                if !self.is_s4_virtual_class(target)
                    && self.s4_classes.contains_key(target)
                    && self.s4_inheritance_distance(target, &anc).is_some()
                {
                    return true;
                }
            }
        }
        !matches!(obj, RVal::S4(_))
            && matches!(
                target,
                "numeric"
                    | "double"
                    | "integer"
                    | "logical"
                    | "character"
                    | "complex"
                    | "raw"
                    | "list"
                    | "matrix"
                    | "data.frame"
            )
    }

    /// Evaluates `as(object, Class, strict = TRUE, ext = NULL)`.
    ///
    /// # Arguments
    /// * `args` - `[object, Class, strict, ext]`.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// Coerced [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] when no coercion path exists or coercion fails validation.
    fn eval_s4_as(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let obj = Self::arg_by_tag_or_pos(args, "object", 0)
            .cloned()
            .ok_or_else(|| rt_err("missing 'object' in as()"))?;
        let target = Self::extract_req_class_name(args, "Class", 1, "missing 'Class' in as()")?;
        let strict = Self::arg_by_tag_or_pos(args, "strict", 2)
            .map(|v| self.eval_scalar_cond(v))
            .transpose()?
            .unwrap_or(true);

        let obj_classes = self.class_of(&obj);
        if obj_classes.first().map(String::as_str) == Some(target.as_str()) {
            return Ok(EvalOutput::vis(obj));
        }

        // 1. Registered `setAs` method along receiver class + superclass chain
        for cls in &obj_classes {
            for anc in self.s4_extends_chain(cls) {
                if let Some(cdef) = self.s4_coercions.get(&(anc, target.clone())).cloned() {
                    return self.invoke_evaluated_callable(cdef.def_fn, vec![(None, obj)], env_id);
                }
            }
        }

        // 2. `is(object, Class)` superclass projection
        if self.s4_value_matches_class(&obj, &target) {
            if !strict || self.is_s4_virtual_class(&target) {
                return Ok(EvalOutput::vis(obj));
            }
            if let RVal::S4(ref s4) = obj {
                if is_base_data_slot_class(&target) {
                    let dv = s4.slots.get(".Data").cloned().unwrap_or(RVal::Null);
                    return self.coerce_to_base_class(dv, &target, env_id);
                }
                let sup_schema = self.s4_all_slots(&target).unwrap_or_default();
                let mut sup_slots = BTreeMap::new();
                for k in sup_schema.keys() {
                    let v = s4.slots.get(k).cloned().unwrap_or(RVal::Null);
                    sup_slots.insert(k.clone(), v);
                }
                let projected = RVal::S4(Rc::new(S4Box {
                    class_name: target,
                    slots: sup_slots,
                }));
                return Ok(EvalOutput::vis(projected));
            }
            return self.coerce_to_base_class(obj, &target, env_id);
        }

        // 3. Upward promotion from S4 superclass instance into concrete S4 subclass
        if let RVal::S4(ref s4) = obj
            && !self.is_s4_virtual_class(&target)
            && self
                .s4_inheritance_distance(&target, &s4.class_name)
                .is_some()
        {
            let proto = self
                .build_s4_prototype_instance(&target)
                .unwrap_or(RVal::Null);
            let promoted = self.default_s4_initialize(proto, vec![(None, obj)], env_id)?;
            return Ok(EvalOutput::vis(promoted));
        }

        // 4. Built-in base vector / tabular coercion on non-S4 values
        if !matches!(obj, RVal::S4(_)) {
            return self.coerce_to_base_class(obj, &target, env_id);
        }

        let from_name = obj_classes.first().map_or("unknown", String::as_str);
        Err(rt_err(format!(
            "no method or default for coercing \"{from_name}\" to \"{target}\""
        ))
        .into())
    }

    /// Coerces a non-S4 value to a built-in R base class (`numeric`, `integer`, `character`, `logical`, `complex`, `raw`, `list`, `matrix`, `data.frame`).
    ///
    /// # Arguments
    /// * `obj` - Source [`RVal`].
    /// * `target` - Target base class name.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// Coerced [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] when `target` is not a recognized base coercion class.
    fn coerce_to_base_class(&mut self, obj: RVal, target: &str, env_id: u32) -> FlowResult {
        let builtin_name = match target {
            "numeric" | "double" => "as.numeric",
            "integer" => "as.integer",
            "logical" => "as.logical",
            "character" => "as.character",
            "complex" => "as.complex",
            "raw" => "as.raw",
            "list" => "as.list",
            "matrix" => "as.matrix",
            "data.frame" => "as.data.frame",
            _ => {
                let classes = self.class_of(&obj);
                let from_name = classes.first().map_or("unknown", String::as_str);
                return Err(rt_err(format!(
                    "no method or default for coercing \"{from_name}\" to \"{target}\""
                ))
                .into());
            }
        };
        let _ = to_raw_vec;
        self.call_builtin(builtin_name, vec![(None, obj)], env_id)
    }

    /// Evaluates `as(object, Class) <- value` (`as<-`).
    ///
    /// # Arguments
    /// * `args` - `[object, Class, value]`.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// Updated object [`EvalOutput`] (invisible).
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] if no replacement coercion or superclass slot mapping exists.
    fn eval_s4_as_replace(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let obj = args.first().map_or(RVal::Null, |(_, v)| v.clone());
        let target = Self::extract_class_name_arg(args.get(1).map_or(&RVal::Null, |(_, v)| v))?;
        let val = args.last().map_or(RVal::Null, |(_, v)| v.clone());

        for cls in self.class_of(&obj) {
            for anc in self.s4_extends_chain(&cls) {
                if let Some(rfn) = self
                    .s4_coercions
                    .get(&(anc, target.clone()))
                    .and_then(|c| c.replace_fn.clone())
                {
                    let out = self.invoke_evaluated_callable(
                        rfn,
                        vec![(None, obj), (Some("value".to_owned()), val)],
                        env_id,
                    )?;
                    return Ok(EvalOutput::invis(out.value));
                }
            }
        }
        if let (RVal::S4(orig_s4), RVal::S4(rep_s4)) = (&obj, &val)
            && self
                .s4_inheritance_distance(&orig_s4.class_name, &target)
                .is_some()
            && self.s4_value_matches_class(&val, &target)
        {
            let sup_schema = self.s4_all_slots(&target).unwrap_or_default();
            let mut merged = orig_s4.slots.clone();
            for k in sup_schema.keys() {
                let _ = rep_s4
                    .slots
                    .get(k)
                    .cloned()
                    .map(|sv| merged.insert(k.clone(), sv));
            }
            let updated = RVal::S4(Rc::new(S4Box {
                class_name: orig_s4.class_name.clone(),
                slots: merged,
            }));
            let _ = self.run_valid_object(&updated, false, false, env_id)?;
            return Ok(EvalOutput::invis(updated));
        }
        Err(rt_err(format!(
            "no 'replace' method defined for as(x, \"{target}\") <- value"
        ))
        .into())
    }

    /// Evaluates `extends(class1, class2 = NULL, maybe = TRUE, fullInfo = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - `[class1, class2, ...]`.
    ///
    /// # Returns
    /// Character vector of extended classes when `class2` is omitted, or logical scalar when `class2` is provided.
    ///
    /// # Errors
    /// Propagates missing `class1` errors.
    fn eval_extends(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let c1 = Self::extract_req_class_name(args, "class1", 0, "missing 'class1' in extends()")?;
        let Some(c2_arg) = Self::arg_by_tag_or_pos(args, "class2", 1)
            .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
        else {
            let chain = self.s4_extends_chain(&c1);
            return Ok(EvalOutput::vis(RVal::chr_vec(
                chain.into_iter().map(Some).collect(),
            )));
        };
        let c2 = Self::extract_class_name_arg(c2_arg)?;
        Ok(EvalOutput::vis(RVal::scalar_bool(
            self.s4_inheritance_distance(&c1, &c2).is_some(),
        )))
    }

    /// Evaluates S4 method/class introspection and removal builtins.
    ///
    /// Covers `selectMethod`, `findMethod`, `getMethod`, `hasMethod`, `existsMethod`, `showMethods`,
    /// `isGeneric`, `getGenerics`, `getClass`, `getClassDef`, `getClasses`, `removeClass`, `removeGeneric`, and `removeMethod`.
    ///
    /// # Arguments
    /// * `name` - Introspection builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    ///
    /// # Returns
    /// Introspection [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing generic/class/method errors when `optional = FALSE`.
    #[allow(clippy::too_many_lines)]
    fn eval_s4_introspection_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
    ) -> FlowResult {
        match name {
            "isGeneric" => {
                let fname = Self::arg_by_tag_or_pos(args, "fdef", 0)
                    .and_then(|v| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .unwrap_or_default();
                let is_g = self.s4_generics.contains_key(&fname)
                    || S4GroupKind::from_group_name(&fname).is_some();
                Ok(EvalOutput::vis(RVal::scalar_bool(is_g)))
            }
            "getGenerics" => {
                let names: Vec<Option<String>> =
                    self.s4_generics.keys().cloned().map(Some).collect();
                Ok(EvalOutput::vis(RVal::chr_vec(names)))
            }
            "getClasses" => {
                let names: Vec<Option<String>> =
                    self.s4_classes.keys().cloned().map(Some).collect();
                Ok(EvalOutput::vis(RVal::chr_vec(names)))
            }
            "getClass" | "getClassDef" => {
                let cname = Self::extract_req_class_name(args, "Class", 0, "missing 'Class'")?;
                let force = Self::arg_by_tag_or_pos(args, ".Force", 1)
                    .map(|v| self.eval_scalar_cond(v))
                    .transpose()?
                    .unwrap_or(false);
                if let Some(rep) = self.build_class_representation(&cname, force) {
                    return Ok(EvalOutput::vis(rep));
                }
                if name == "getClassDef" {
                    return Ok(EvalOutput::vis(RVal::Null));
                }
                Err(rt_err(format!("“{cname}” is not a defined class")).into())
            }
            "selectMethod" | "getMethod" | "findMethod" | "hasMethod" | "existsMethod" => {
                let fname = Self::arg_by_tag_or_pos(args, "f", 0)
                    .and_then(|v| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .ok_or_else(|| rt_err(format!("missing 'f' in {name}")))?;
                let sig_arg = Self::arg_by_tag_or_pos(args, "signature", 1)
                    .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null));
                let sig_vec: Vec<String> = if let Some(sv) = sig_arg {
                    to_chr_vec(sv)?.into_iter().flatten().collect()
                } else {
                    Vec::new()
                };
                if matches!(name, "hasMethod" | "existsMethod") && sig_vec.is_empty() {
                    let has_any = self
                        .s4_generics
                        .get(&fname)
                        .is_some_and(|g| name == "hasMethod" || !g.methods.is_empty());
                    return Ok(EvalOutput::vis(RVal::scalar_bool(has_any)));
                }
                let optional = Self::arg_by_tag_or_pos(args, "optional", usize::MAX)
                    .map(|v| self.eval_scalar_cond(v))
                    .transpose()?
                    .unwrap_or(false);
                let use_inherited = if name == "selectMethod" {
                    Self::arg_by_tag_or_pos(args, "useInherited", usize::MAX)
                        .map(|v| self.eval_scalar_cond(v))
                        .transpose()?
                        .unwrap_or(true)
                } else {
                    false
                };
                let Some(gdef) = self.s4_generics.get(&fname) else {
                    return match name {
                        "hasMethod" | "existsMethod" => {
                            Ok(EvalOutput::vis(RVal::scalar_bool(false)))
                        }
                        "findMethod" => {
                            Ok(EvalOutput::vis(RVal::list_with_names(Vec::new(), None)))
                        }
                        _ if optional => Ok(EvalOutput::vis(RVal::Null)),
                        _ => Err(rt_err(format!("no generic function '{fname}'")).into()),
                    };
                };
                let norm_sig = sig_arg.map_or_else(
                    || vec!["ANY".to_owned(); gdef.param_names.len()],
                    |sv| Self::normalize_s4_signature(sv, &sig_vec, &gdef.param_names),
                );
                if !use_inherited {
                    let exact_fn = gdef
                        .methods
                        .iter()
                        .find(|m| m.signature == norm_sig)
                        .map(|m| m.method_fn.clone());
                    return match (name, exact_fn) {
                        ("hasMethod" | "existsMethod", found) => {
                            Ok(EvalOutput::vis(RVal::scalar_bool(found.is_some())))
                        }
                        ("findMethod", Some(_)) => Ok(EvalOutput::vis(RVal::list_with_names(
                            vec![RVal::Env(Self::GLOBAL_ENV)],
                            None,
                        ))),
                        ("findMethod", None) => {
                            Ok(EvalOutput::vis(RVal::list_with_names(Vec::new(), None)))
                        }
                        (_, Some(mfn)) => Ok(EvalOutput::vis(mfn)),
                        (_, None) if optional => Ok(EvalOutput::vis(RVal::Null)),
                        _ => Err(rt_err(format!(
                            "no method defined for function '{fname}' and signature {}",
                            norm_sig.join(", ")
                        ))
                        .into()),
                    };
                }
                let per_pos: Vec<Vec<String>> = norm_sig.iter().map(|s| vec![s.clone()]).collect();
                let groups = S4GroupKind::enclosing_groups(&fname);
                let mut chain_names = vec![(fname.as_str(), 0)];
                for (idx, grp) in groups.iter().enumerate() {
                    chain_names.push((grp.as_str(), idx.saturating_add(1)));
                }
                let (ranked, _, _, default_fn) = self.rank_s4_candidates(&chain_names, &per_pos);
                if let Some(best) = ranked.first() {
                    return Ok(EvalOutput::vis(best.method_fn.clone()));
                }
                if let Some(dfn) = default_fn {
                    return Ok(EvalOutput::vis(dfn));
                }
                if optional {
                    return Ok(EvalOutput::vis(RVal::Null));
                }
                Err(rt_err(format!(
                    "no inherited method found for function '{fname}' and signature {}",
                    norm_sig.join(", ")
                ))
                .into())
            }
            "showMethods" => {
                let f_filter: Vec<String> = if let Some(fv) = Self::arg_by_tag_or_pos(args, "f", 0)
                    .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
                {
                    to_chr_vec(fv)?.into_iter().flatten().collect()
                } else {
                    Vec::new()
                };
                let cls_filter: Vec<String> = if let Some(cv) =
                    Self::arg_by_tag_or_pos(args, "classes", usize::MAX)
                        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
                {
                    to_chr_vec(cv)?.into_iter().flatten().collect()
                } else {
                    Vec::new()
                };
                let print_to = Self::arg_by_tag_or_pos(args, "printTo", usize::MAX)
                    .map(|v| self.eval_scalar_cond(v))
                    .transpose()?
                    .unwrap_or(true);
                let mut lines: Vec<String> = Vec::new();
                for (gname, gdef) in &self.s4_generics {
                    if !f_filter.is_empty() && !f_filter.iter().any(|f| f == gname) {
                        continue;
                    }
                    let matching_methods: Vec<&S4MethodDef> = gdef
                        .methods
                        .iter()
                        .filter(|m| {
                            cls_filter.is_empty()
                                || m.signature
                                    .iter()
                                    .any(|s| cls_filter.iter().any(|cf| cf == s))
                        })
                        .collect();
                    if matching_methods.is_empty() && !cls_filter.is_empty() {
                        continue;
                    }
                    lines.push(format!("Function: {gname}"));
                    if matching_methods.is_empty() {
                        lines.push("<No methods>".to_owned());
                    } else {
                        for m in matching_methods {
                            let pairs: Vec<String> = gdef
                                .param_names
                                .iter()
                                .zip(&m.signature)
                                .map(|(p, s)| format!("{p}=\"{s}\""))
                                .collect();
                            lines.push(pairs.join(", "));
                        }
                    }
                }
                if print_to && !lines.is_empty() {
                    self.emit_stdout_str(&format!("{}\n", lines.join("\n")));
                }
                Ok(EvalOutput::invis(RVal::chr_vec(
                    lines.into_iter().map(Some).collect(),
                )))
            }
            "removeClass" => {
                let cname = Self::extract_req_class_name(
                    args,
                    "Class",
                    0,
                    "missing 'Class' in removeClass",
                )?;
                let removed = self.s4_classes.remove(&cname).is_some();
                let _ = self.ref_classes.remove(&cname);
                for udef in self.s4_classes.values_mut() {
                    udef.union_members.retain(|m| m != &cname);
                    udef.contains.retain(|c| c != &cname);
                }
                if removed {
                    self.s4_dispatch_epoch.bump();
                }
                Ok(EvalOutput::vis(RVal::scalar_bool(removed)))
            }
            "removeGeneric" => {
                let fname = Self::arg_by_tag_or_pos(args, "f", 0)
                    .and_then(|v| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .ok_or_else(|| rt_err("missing 'f' in removeGeneric"))?;
                let removed_def = self.s4_generics.remove(&fname);
                let removed = removed_def.is_some();
                if let Some(gdef) = removed_def {
                    if let Some(RVal::Closure(orig_cl)) = gdef.default_fn {
                        self.set_var(Self::GLOBAL_ENV, fname, RVal::Closure(orig_cl));
                    } else {
                        let _ = self
                            .envs
                            .get_mut(usize::try_from(Self::GLOBAL_ENV).unwrap_or(2))
                            .map(|env| env.bindings.remove(&fname));
                    }
                    self.s4_dispatch_epoch.bump();
                }
                Ok(EvalOutput::vis(RVal::scalar_bool(removed)))
            }
            _ => {
                // `removeMethod(f, signature)`
                let fname = Self::arg_by_tag_or_pos(args, "f", 0)
                    .and_then(|v| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .ok_or_else(|| rt_err("missing 'f' in removeMethod"))?;
                let sig_val = Self::arg_by_tag_or_pos(args, "signature", 1)
                    .ok_or_else(|| rt_err("missing 'signature' in removeMethod"))?;
                let sig_vec: Vec<String> = to_chr_vec(sig_val)?.into_iter().flatten().collect();
                let Some(gdef) = self.s4_generics.get_mut(&fname) else {
                    return Ok(EvalOutput::vis(RVal::scalar_bool(false)));
                };
                let norm = Self::normalize_s4_signature(sig_val, &sig_vec, &gdef.param_names);
                let before = gdef.methods.len();
                gdef.methods.retain(|m| m.signature != norm);
                let removed = gdef.methods.len() < before;
                if removed {
                    self.s4_dispatch_epoch.bump();
                }
                Ok(EvalOutput::vis(RVal::scalar_bool(removed)))
            }
        }
    }

    /// Builds an S4 `"classRepresentation"` object describing `cname`.
    ///
    /// # Arguments
    /// * `cname` - Class name.
    /// * `force_builtin` - When `true`, synthesizes a representation for built-in R types even if not in `s4_classes`.
    ///
    /// # Returns
    /// `Some(RVal::S4)` representation when defined (or forced), else `None`.
    #[must_use]
    fn build_class_representation(&self, cname: &str, force_builtin: bool) -> Option<RVal> {
        let (all_slots, contains, is_virt, is_sealed) = if let Some(def) =
            self.s4_classes.get(cname)
        {
            (
                self.s4_all_slots(cname).unwrap_or_default(),
                def.contains.clone(),
                def.is_virtual,
                def.sealed,
            )
        } else if force_builtin || is_builtin_virtual_class(cname) || is_base_data_slot_class(cname)
        {
            (
                BTreeMap::new(),
                Vec::new(),
                is_builtin_virtual_class(cname),
                true,
            )
        } else {
            return None;
        };

        let mut slot_names = Vec::with_capacity(all_slots.len());
        let mut slot_types = Vec::with_capacity(all_slots.len());
        for (sn, st) in all_slots {
            slot_names.push(Some(sn));
            slot_types.push(Some(st));
        }
        let slots_chr = RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Character(slot_types),
            RAttrs {
                names: (!slot_names.is_empty()).then_some(slot_names),
                ..RAttrs::default()
            },
        )));

        let mut rep_slots = BTreeMap::new();
        rep_slots.insert("className".to_owned(), RVal::scalar_str(cname.to_owned()));
        rep_slots.insert("slots".to_owned(), slots_chr);
        rep_slots.insert(
            "contains".to_owned(),
            RVal::chr_vec(contains.into_iter().map(Some).collect()),
        );
        rep_slots.insert("virtual".to_owned(), RVal::scalar_bool(is_virt));
        rep_slots.insert("sealed".to_owned(), RVal::scalar_bool(is_sealed));
        Some(RVal::S4(Rc::new(S4Box {
            class_name: "classRepresentation".to_owned(),
            slots: rep_slots,
        })))
    }

    /// Evaluates `setOldClass(Classes, prototype, where, test, S4Class)` S3-in-S4 bridging.
    ///
    /// Registers S3 class vectors (`"data.frame"`, `"Date"`, `c("POSIXct", "POSIXt")`, `"factor"`, `"lm"`, etc.)
    /// for S4 slot types and S4 multiple-dispatch signatures.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    ///
    /// # Returns
    /// Invisible `NULL` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing or empty `Classes` errors.
    fn eval_set_old_class(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let cls_val = Self::arg_by_tag_or_pos(args, "Classes", 0)
            .ok_or_else(|| rt_err("missing 'Classes' in setOldClass"))?;
        let classes: Vec<String> = to_chr_vec(cls_val)?
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect();
        if classes.is_empty() {
            return Err(rt_err("'Classes' must be a non-empty character vector").into());
        }
        let explicit_proto = Self::arg_by_tag_or_pos(args, "prototype", 1)
            .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
            .cloned();
        let s4_slots: BTreeMap<String, String> = if let Some(s4c) =
            Self::arg_by_tag_or_pos(args, "S4Class", 4)
                .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
        {
            let s4name = Self::extract_class_name_arg(s4c)?;
            self.s4_all_slots(&s4name).unwrap_or_default()
        } else {
            BTreeMap::new()
        };

        // Register from most general (`classes.last()`) to most specific (`classes[0]`):
        // `c("ordered", "factor")` => `factor -> oldClass`, `ordered -> factor`!
        for (idx, cur) in classes.iter().enumerate().rev() {
            let tail_slice = classes.get(idx..).unwrap_or_default();
            let next_sup = classes
                .get(idx.saturating_add(1))
                .cloned()
                .unwrap_or_else(|| "oldClass".to_owned());
            let proto_obj = if idx == 0 {
                explicit_proto
                    .clone()
                    .unwrap_or_else(|| default_old_class_prototype(tail_slice))
            } else {
                default_old_class_prototype(tail_slice)
            };
            let mut proto_map = BTreeMap::new();
            proto_map.insert(".S3Prototype".to_owned(), proto_obj);
            let direct_slots = if idx == 0 {
                s4_slots.clone()
            } else {
                BTreeMap::new()
            };
            self.s4_classes.insert(
                cur.clone(),
                S4ClassDef {
                    name: cur.clone(),
                    slots: direct_slots,
                    contains: vec![next_sup],
                    is_virtual: false,
                    union_members: Vec::new(),
                    prototype: proto_map,
                    validity: None,
                    sealed: false,
                    is_old_class: true,
                },
            );
        }
        self.s4_dispatch_epoch.bump();
        Ok(EvalOutput::invis(RVal::Null))
    }

    // =========================================================================
    // Phase 10.2: `ReferenceClasses` (`setRefClass`) Engine
    // =========================================================================

    /// Evaluates `setRefClass(Class, fields, contains, methods, ...)` registering a reference class.
    ///
    /// Returns its generator object exposing `$new`, `$methods`, `$fields`, `$lock`, `$accessors`, and `$help`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Defining lexical environment id.
    ///
    /// # Returns
    /// Reference class generator [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing `Class` or malformed `fields`/`contains`/`methods` errors.
    fn eval_set_ref_class(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let cname =
            Self::extract_req_class_name(args, "Class", 0, "missing 'Class' in setRefClass")?;
        let contains: Vec<String> = if let Some(cv) = Self::arg_by_tag_or_pos(args, "contains", 2)
            .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
        {
            to_chr_vec(cv)?.into_iter().flatten().collect()
        } else {
            Vec::new()
        };

        let mut merged_fields: BTreeMap<String, RefFieldSpec> = BTreeMap::new();
        let mut merged_methods: BTreeMap<String, (String, RVal)> = BTreeMap::new();
        let mut locked_fields: BTreeSet<String> = BTreeSet::new();
        for sup in &contains {
            if let Some(sup_def) = self.ref_classes.get(sup) {
                for (fk, fv) in &sup_def.fields {
                    merged_fields.insert(fk.clone(), fv.clone());
                }
                for (mk, mv) in &sup_def.methods {
                    merged_methods.insert(mk.clone(), mv.clone());
                }
                locked_fields.extend(sup_def.locked_fields.iter().cloned());
            }
        }

        if let Some(fv) = Self::arg_by_tag_or_pos(args, "fields", 1)
            .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
        {
            Self::parse_ref_class_fields(fv, &mut merged_fields)?;
        }

        let mut direct_methods: BTreeMap<String, RVal> = BTreeMap::new();
        if let Some(mv) = Self::arg_by_tag_or_pos(args, "methods", 3)
            .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
        {
            Self::parse_ref_class_methods(mv, &cname, &mut direct_methods, &mut merged_methods)?;
        }

        let mut s4_contains = contains.clone();
        if !s4_contains.iter().any(|c| c == "envRefClass") {
            s4_contains.push("envRefClass".to_owned());
        }
        let mut s4_slots = BTreeMap::new();
        s4_slots.insert(".xData".to_owned(), "environment".to_owned());
        self.s4_classes.insert(
            cname.clone(),
            S4ClassDef {
                name: cname.clone(),
                slots: s4_slots,
                contains: s4_contains,
                is_virtual: false,
                union_members: Vec::new(),
                prototype: BTreeMap::new(),
                validity: None,
                sealed: false,
                is_old_class: false,
            },
        );
        self.ref_classes.insert(
            cname.clone(),
            RefClassDef {
                name: cname.clone(),
                fields: merged_fields,
                contains,
                direct_methods,
                methods: merged_methods,
                locked_fields,
                defining_env: env_id,
            },
        );
        self.s4_dispatch_epoch.bump();
        Ok(EvalOutput::vis(self.build_ref_generator_object(&cname)))
    }

    /// Parses `fields` (`character` vector or `list` of class strings / active accessor closures)
    /// for `setRefClass`.
    ///
    /// # Arguments
    /// * `fv` - `fields` argument [`RVal`].
    /// * `out` - Destination field specification map.
    ///
    /// # Returns
    /// `Ok(())` on valid field definitions.
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] when `fv` is neither a character vector nor a named list.
    fn parse_ref_class_fields(
        fv: &RVal,
        out: &mut BTreeMap<String, RefFieldSpec>,
    ) -> FlowResult<()> {
        if let RVal::List(lb) = fv {
            let nms = lb.attrs.names.as_deref().unwrap_or(&[]);
            for (idx, elem) in lb.elems.iter().enumerate() {
                let fname = nms
                    .get(idx)
                    .and_then(Option::as_deref)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| rt_err("all elements of 'fields' list must be named"))?;
                match elem {
                    RVal::Closure(_) | RVal::Builtin(_) => {
                        out.insert(fname.to_owned(), RefFieldSpec::ActiveAccessor(elem.clone()));
                    }
                    RVal::Null
                    | RVal::MissingArg
                    | RVal::Symbol(_)
                    | RVal::Atomic(_)
                    | RVal::CompactSeq(..)
                    | RVal::AltRep(_)
                    | RVal::List(_)
                    | RVal::Call(_)
                    | RVal::Env(_)
                    | RVal::S4(_)
                    | RVal::ExternalPtr(_)
                    | RVal::WeakRef(_) => {
                        let cls = to_chr_vec(elem)?
                            .first()
                            .and_then(Option::as_deref)
                            .unwrap_or("ANY")
                            .to_owned();
                        out.insert(fname.to_owned(), RefFieldSpec::TypedClass(cls));
                    }
                }
            }
            return Ok(());
        }
        let strs = to_chr_vec(fv)?;
        if let Some(nms) = fv.attrs().and_then(|a| a.names.as_ref())
            && nms
                .iter()
                .any(|n| n.as_deref().is_some_and(|s| !s.is_empty()))
        {
            for (nm_opt, ty_opt) in nms.iter().zip(strs) {
                let nm = nm_opt.as_deref().unwrap_or("");
                let ty = ty_opt.unwrap_or_else(|| "ANY".to_owned());
                if !nm.is_empty() {
                    out.insert(nm.to_owned(), RefFieldSpec::TypedClass(ty));
                }
            }
        } else {
            for fname in strs.into_iter().flatten() {
                if !fname.is_empty() {
                    out.insert(fname, RefFieldSpec::TypedClass("ANY".to_owned()));
                }
            }
        }
        Ok(())
    }

    /// Parses `methods = list(m1 = function(...) ..., ...)` into `direct_methods` and `merged_methods`.
    ///
    /// # Arguments
    /// * `mv` - Named `list` of method closures.
    /// * `cname` - Defining reference class name.
    /// * `direct_methods` - Direct class methods map.
    /// * `merged_methods` - Merged `(defining_class, closure)` map.
    ///
    /// # Returns
    /// `Ok(())` when all entries are named callables.
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] when `mv` is not a list or contains non-functions.
    fn parse_ref_class_methods(
        mv: &RVal,
        cname: &str,
        direct_methods: &mut BTreeMap<String, RVal>,
        merged_methods: &mut BTreeMap<String, (String, RVal)>,
    ) -> FlowResult<()> {
        let RVal::List(lb) = mv else {
            return Err(rt_err("'methods' in setRefClass must be a named list").into());
        };
        let nms = lb.attrs.names.as_deref().unwrap_or(&[]);
        for (idx, elem) in lb.elems.iter().enumerate() {
            let mname = nms
                .get(idx)
                .and_then(Option::as_deref)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| rt_err("all elements of 'methods' must be named"))?;
            if !matches!(elem, RVal::Closure(_) | RVal::Builtin(_)) {
                return Err(rt_err(format!("method '{mname}' must be a function")).into());
            }
            direct_methods.insert(mname.to_owned(), elem.clone());
            merged_methods.insert(mname.to_owned(), (cname.to_owned(), elem.clone()));
        }
        Ok(())
    }

    /// Builds the ReferenceClass generator object exposing `$new(...)`, `$methods(...)`,
    /// `$fields()`, `$lock(...)`, `$accessors(...)`, and `$help(...)`.
    ///
    /// # Arguments
    /// * `cname` - Registered ReferenceClass name.
    ///
    /// # Returns
    /// Generator [`RVal::Env`] classed `c("refObjectGenerator", "envRefGenerator")`.
    #[must_use]
    pub fn build_ref_generator_object(&mut self, cname: &str) -> RVal {
        let gen_env = self.alloc_env(Some(Self::BASE_ENV));
        let _ = self.env_attrs_mut(gen_env).map(|at| {
            at.class = Some(vec![
                "refObjectGenerator".to_owned(),
                "envRefGenerator".to_owned(),
            ]);
        });
        self.set_var(
            gen_env,
            "className".to_owned(),
            RVal::scalar_str(cname.to_owned()),
        );
        for op in ["new", "methods", "fields", "lock", "accessors", "help"] {
            let fn_val = self.make_variadic_bridge_closure(
                ".rook_refgen_op",
                vec![
                    RVal::scalar_str(cname.to_owned()),
                    RVal::scalar_str(op.to_owned()),
                ],
                gen_env,
            );
            self.set_var(gen_env, op.to_owned(), fn_val);
        }
        RVal::Env(gen_env)
    }

    /// Looks up a registered [`RefClassDef`] by class name.
    ///
    /// # Arguments
    /// * `cname` - ReferenceClass name.
    ///
    /// # Returns
    /// Cloned [`RefClassDef`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] when `cname` is not a registered ReferenceClass.
    fn get_ref_class_def(&self, cname: &str) -> FlowResult<RefClassDef> {
        self.ref_classes
            .get(cname)
            .cloned()
            .ok_or_else(|| rt_err(format!("unknown reference class '{cname}'")).into())
    }

    /// Extracts `(class_name, xdata_env_id)` from a ReferenceClass [`RVal::S4`] instance.
    ///
    /// # Arguments
    /// * `inst` - Candidate ReferenceClass instance.
    ///
    /// # Returns
    /// `(class_name, env_id)`.
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] if `inst` is not an S4 object with an `.xData` environment.
    fn extract_ref_instance_env(inst: &RVal) -> FlowResult<(String, u32)> {
        if let RVal::S4(s4) = inst
            && let Some(RVal::Env(eid)) = s4.slots.get(".xData")
        {
            return Ok((s4.class_name.clone(), *eid));
        }
        Err(rt_err("invalid ReferenceClass instance").into())
    }

    /// Synthesizes `function(...) <builtin_name>(prefix_args..., list(...))`.
    ///
    /// # Arguments
    /// * `builtin_name` - Target internal builtin symbol.
    /// * `prefix_args` - Leading literal/symbol expressions passed before `list(...)`.
    /// * `env_id` - Enclosing lexical environment id.
    ///
    /// # Returns
    /// [`RVal::Closure`] forwarding `...` as a named `list(...)`.
    fn make_variadic_bridge_closure(
        &mut self,
        builtin_name: &str,
        prefix_args: Vec<RVal>,
        env_id: u32,
    ) -> RVal {
        let list_dots = RVal::Call(Rc::new(LangCall {
            head: RVal::Symbol("list".to_owned()),
            args: vec![(None, RVal::Symbol("...".to_owned()))],
            attrs: RAttrs::default(),
        }));
        let mut call_args: Vec<(Option<String>, RVal)> =
            prefix_args.into_iter().map(|e| (None, e)).collect();
        call_args.push((None, list_dots));
        let body = RVal::Call(Rc::new(LangCall {
            head: RVal::Symbol(builtin_name.to_owned()),
            args: call_args,
            attrs: RAttrs::default(),
        }));
        let params = vec![FormalSpec {
            name: "...".to_owned(),
            default_expr: None,
            is_dots: true,
        }];
        let cid = self.fresh_id();
        RVal::Closure(Rc::new(ClosureVal::new(
            cid,
            params,
            body,
            env_id,
            self.base_guard_epoch,
        )))
    }

    /// Extracts `(optional_tag, RVal)` argument pairs from a `list(...)` [`RVal`].
    ///
    /// # Arguments
    /// * `list_val` - [`RVal::List`] captured from `list(...)`.
    ///
    /// # Returns
    /// Unpacked `(optional_tag, RVal)` vector.
    #[must_use]
    fn unpack_forwarded_list_args(list_val: &RVal) -> Vec<(Option<String>, RVal)> {
        let RVal::List(lb) = list_val else {
            return Vec::new();
        };
        let nms = lb.attrs.names.as_deref().unwrap_or(&[]);
        lb.elems
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let tag = nms
                    .get(i)
                    .and_then(Option::as_deref)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                (tag, v.clone())
            })
            .collect()
    }

    /// Dispatches generator operations (`.rook_refgen_op(cname, op, args_list)`):
    /// `$new`, `$methods`, `$fields`, `$lock`, `$accessors`, `$help`.
    ///
    /// # Arguments
    /// * `args` - `[cname, op, args_list]`.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// Operation [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates unknown class, field lock, accessor, or method registration errors.
    #[allow(clippy::too_many_lines)]
    fn eval_refgen_op(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let cname = args
            .first()
            .and_then(|(_, v)| to_chr_vec(v).ok())
            .and_then(|v| v.first().cloned().flatten())
            .unwrap_or_default();
        let op = args
            .get(1)
            .and_then(|(_, v)| to_chr_vec(v).ok())
            .and_then(|v| v.first().cloned().flatten())
            .unwrap_or_default();
        let forwarded =
            Self::unpack_forwarded_list_args(args.get(2).map_or(&RVal::Null, |(_, v)| v));
        let cur_def = self.get_ref_class_def(&cname)?;

        match op.as_str() {
            "new" => {
                let inst = self.instantiate_ref_class(&cname, forwarded, env_id)?;
                Ok(EvalOutput::vis(inst))
            }
            "fields" => {
                let mut fnames = Vec::with_capacity(cur_def.fields.len());
                let mut ftypes = Vec::with_capacity(cur_def.fields.len());
                for (fk, spec) in &cur_def.fields {
                    fnames.push(Some(fk.clone()));
                    let ty = match spec {
                        RefFieldSpec::TypedClass(c) => c.clone(),
                        RefFieldSpec::ActiveAccessor(_) => "activeBindingFunction".to_owned(),
                    };
                    ftypes.push(Some(ty));
                }
                let res = RVal::Atomic(Rc::new(VecBox::new(
                    AtomicStorage::Character(ftypes),
                    RAttrs {
                        names: (!fnames.is_empty()).then_some(fnames),
                        ..RAttrs::default()
                    },
                )));
                Ok(EvalOutput::vis(res))
            }
            "methods" => {
                if forwarded.is_empty() {
                    let mnames: Vec<Option<String>> =
                        cur_def.methods.keys().cloned().map(Some).collect();
                    return Ok(EvalOutput::vis(RVal::chr_vec(mnames)));
                }
                let pairs: Vec<(Option<String>, RVal)> =
                    if let [(None, RVal::List(single_lb))] = forwarded.as_slice() {
                        Self::unpack_forwarded_list_args(&RVal::List(single_lb.clone()))
                    } else {
                        forwarded
                    };
                let mut added = Vec::new();
                for (mtag, mfn) in pairs {
                    let mname = mtag.ok_or_else(|| {
                        rt_err("all arguments to $methods(...) must be named functions")
                    })?;
                    if !matches!(mfn, RVal::Closure(_) | RVal::Builtin(_)) {
                        return Err(rt_err(format!("method '{mname}' must be a function")).into());
                    }
                    let _ = self.ref_classes.get_mut(&cname).map(|rdef| {
                        rdef.direct_methods.insert(mname.clone(), mfn.clone());
                        rdef.methods.insert(mname.clone(), (cname.clone(), mfn));
                    });
                    added.push(Some(mname));
                }
                Ok(EvalOutput::invis(RVal::chr_vec(added)))
            }
            "lock" => {
                if forwarded.is_empty() {
                    let locked: Vec<Option<String>> =
                        cur_def.locked_fields.iter().cloned().map(Some).collect();
                    return Ok(EvalOutput::vis(RVal::chr_vec(locked)));
                }
                let mut to_lock = Vec::new();
                for (_, v) in &forwarded {
                    for s in to_chr_vec(v)?.into_iter().flatten() {
                        to_lock.push(s);
                    }
                }
                for f in &to_lock {
                    if !cur_def.fields.contains_key(f) {
                        return Err(rt_err(format!(
                            "'{f}' is not a field of reference class '{cname}'"
                        ))
                        .into());
                    }
                }
                let _ = self.ref_classes.get_mut(&cname).map(|rdef| {
                    for f in &to_lock {
                        let _ = rdef.locked_fields.insert(f.clone());
                    }
                });
                Ok(EvalOutput::invis(RVal::chr_vec(
                    to_lock.into_iter().map(Some).collect(),
                )))
            }
            "accessors" => {
                let mut fnames = Vec::new();
                for (_, v) in &forwarded {
                    for s in to_chr_vec(v)?.into_iter().flatten() {
                        fnames.push(s);
                    }
                }
                for f in &fnames {
                    if !cur_def.fields.contains_key(f) {
                        return Err(rt_err(format!(
                            "'{f}' is not a field of reference class '{cname}'"
                        ))
                        .into());
                    }
                    let cap = capitalize_accessor_name(f);
                    let getter_name = format!("get{cap}");
                    let setter_name = format!("set{cap}");
                    let getter_cl = self.make_ref_accessor_closure(f, false, cur_def.defining_env);
                    let setter_cl = self.make_ref_accessor_closure(f, true, cur_def.defining_env);
                    let _ = self.ref_classes.get_mut(&cname).map(|rdef| {
                        rdef.direct_methods
                            .insert(getter_name.clone(), getter_cl.clone());
                        rdef.methods.insert(getter_name, (cname.clone(), getter_cl));
                        rdef.direct_methods
                            .insert(setter_name.clone(), setter_cl.clone());
                        rdef.methods.insert(setter_name, (cname.clone(), setter_cl));
                    });
                }
                Ok(EvalOutput::invis(RVal::chr_vec(
                    fnames.into_iter().map(Some).collect(),
                )))
            }
            _ => {
                let topic = forwarded
                    .first()
                    .and_then(|(_, v)| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .unwrap_or_default();
                let summary = if topic.is_empty() {
                    format!("Reference class \"{cname}\"")
                } else {
                    format!("Reference class \"{cname}\" topic: {topic}")
                };
                Ok(EvalOutput::invis(RVal::scalar_str(summary)))
            }
        }
    }

    /// Synthesizes `get<Field> <- function() .rook_refinst_op(.self, "field", list("<f>"))`
    /// or `set<Field> <- function(value) .rook_refinst_op(.self, "field", list("<f>", value))`.
    ///
    /// # Arguments
    /// * `field_name` - Target field name.
    /// * `is_setter` - `true` for `set<Field>(value)`, `false` for `get<Field>()`.
    /// * `def_env` - Defining lexical environment id.
    ///
    /// # Returns
    /// Accessor [`RVal::Closure`].
    fn make_ref_accessor_closure(
        &mut self,
        field_name: &str,
        is_setter: bool,
        def_env: u32,
    ) -> RVal {
        let mut list_args = vec![(None, RVal::scalar_str(field_name.to_owned()))];
        let params = if is_setter {
            list_args.push((None, RVal::Symbol("value".to_owned())));
            vec![FormalSpec {
                name: "value".to_owned(),
                default_expr: None,
                is_dots: false,
            }]
        } else {
            Vec::new()
        };
        let list_call = RVal::Call(Rc::new(LangCall {
            head: RVal::Symbol("list".to_owned()),
            args: list_args,
            attrs: RAttrs::default(),
        }));
        let body = RVal::Call(Rc::new(LangCall {
            head: RVal::Symbol(".rook_refinst_op".to_owned()),
            args: vec![
                (None, RVal::Symbol(".self".to_owned())),
                (None, RVal::scalar_str("field".to_owned())),
                (None, list_call),
            ],
            attrs: RAttrs::default(),
        }));
        let cid = self.fresh_id();
        RVal::Closure(Rc::new(ClosureVal::new(
            cid,
            params,
            body,
            def_env,
            self.base_guard_epoch,
        )))
    }

    /// Re-parents `closure_val` onto `new_env` so lexical variable lookups and `<<-` field mutations
    /// resolve directly inside a ReferenceClass instance's environment chain.
    ///
    /// # Arguments
    /// * `closure_val` - Original method or active-binding [`RVal`].
    /// * `new_env` - Instance or method-scope environment id.
    ///
    /// # Returns
    /// Re-parented [`RVal`].
    fn reparent_closure_to_env(&mut self, closure_val: &RVal, new_env: u32) -> RVal {
        let RVal::Closure(cl) = closure_val else {
            return closure_val.clone();
        };
        let cid = self.fresh_id();
        let mut cloned = ClosureVal::new(
            cid,
            cl.params.clone(),
            cl.body.clone(),
            new_env,
            self.base_guard_epoch,
        );
        cloned.attrs = cl.attrs.clone();
        RVal::Closure(Rc::new(cloned))
    }

    /// Instantiates a `ReferenceClasses` instance (`Gen$new(...)` or `new("RefCls", ...)`).
    ///
    /// # Arguments
    /// * `cname` - Registered ReferenceClass name.
    /// * `init_args` - Constructor `(optional_tag, RVal)` arguments.
    /// * `caller_env` - Active caller environment id.
    ///
    /// # Returns
    /// Constructed [`RVal::S4`] holding `.xData = RVal::Env(inst_env)`.
    ///
    /// # Errors
    /// Propagates unknown field, field type mismatch, or custom `initialize` errors.
    pub fn instantiate_ref_class(
        &mut self,
        cname: &str,
        init_args: Vec<(Option<String>, RVal)>,
        caller_env: u32,
    ) -> FlowResult<RVal> {
        let rdef = self.get_ref_class_def(cname)?;
        let inst_env = self.alloc_env(Some(rdef.defining_env));

        // 1. Populate default field slots and active-binding function fields
        for (fname, spec) in &rdef.fields {
            match spec {
                RefFieldSpec::TypedClass(req_cls) => {
                    let def_v = self.default_s4_slot_value(req_cls);
                    self.set_var(inst_env, fname.clone(), def_v);
                }
                RefFieldSpec::ActiveAccessor(acc_fn) => {
                    let scoped_acc = self.reparent_closure_to_env(acc_fn, inst_env);
                    let ab_id =
                        ActiveBindingId::from_raw(self.fresh_id()).unwrap_or(ActiveBindingId::MIN);
                    let _ = usize::try_from(inst_env)
                        .ok()
                        .and_then(|i| self.envs.get_mut(i))
                        .map(|e| {
                            e.bindings.insert(
                                fname.clone(),
                                VarSlot::ActiveBinding {
                                    id: ab_id,
                                    func: scoped_acc,
                                    locked: false,
                                },
                            )
                        });
                }
            }
        }

        // 2. Construct the `RVal::S4` wrapper and bind `.self` & `.refClassName`
        let mut s4_slots = BTreeMap::new();
        s4_slots.insert(".xData".to_owned(), RVal::Env(inst_env));
        let inst_val = RVal::S4(Rc::new(S4Box {
            class_name: cname.to_owned(),
            slots: s4_slots,
        }));
        self.set_var(inst_env, ".self".to_owned(), inst_val.clone());

        // 3. Bind standard `envRefClass` helper methods (`field`, `initFields`, `copy`, `getRefClass`, `getClass`, `show`)
        for std_op in [
            "field",
            "initFields",
            "copy",
            "getRefClass",
            "getClass",
            "show",
        ] {
            if !rdef.methods.contains_key(std_op) {
                let bridge = self.make_variadic_bridge_closure(
                    ".rook_refinst_op",
                    vec![
                        RVal::Symbol(".self".to_owned()),
                        RVal::scalar_str(std_op.to_owned()),
                    ],
                    inst_env,
                );
                self.set_var(inst_env, std_op.to_owned(), bridge);
            }
        }

        // 4. Bind user & inherited methods (each in a dedicated child scope of `inst_env` carrying lexical `callSuper`!)
        for (mname, (owner_cls, mfn)) in &rdef.methods {
            let scoped_m = self.bind_ref_method_with_super(inst_env, owner_cls, mname, mfn);
            self.set_var(inst_env, mname.clone(), scoped_m);
        }

        // 5. Run custom `initialize(...)` if defined, else `initFields(...)`
        if let Some(init_m) = usize::try_from(inst_env)
            .ok()
            .and_then(|i| self.envs.get(i))
            .and_then(|e| match e.bindings.get("initialize") {
                Some(VarSlot::Eager(v)) => Some(v.clone()),
                _ => None,
            })
        {
            let _ = self.invoke_evaluated_callable(init_m, init_args, caller_env)?;
        } else {
            self.apply_ref_init_fields(&inst_val, init_args)?;
        }

        // 6. Lock read-only `$lock(...)` fields AFTER construction completes!
        for lf in &rdef.locked_fields {
            self.lock_single_binding_in_env(inst_env, lf);
        }
        Ok(inst_val)
    }

    /// Wraps `mfn` in a method-scope child environment of `inst_env` defining `callSuper(...)`
    /// anchored statically to `(owner_cls, mname)`.
    ///
    /// # Arguments
    /// * `inst_env` - Instance reference environment id.
    /// * `owner_cls` - Class name that defined `mfn`.
    /// * `mname` - Method name.
    /// * `mfn` - Original method closure.
    ///
    /// # Returns
    /// Scoped method [`RVal`].
    fn bind_ref_method_with_super(
        &mut self,
        inst_env: u32,
        owner_cls: &str,
        mname: &str,
        mfn: &RVal,
    ) -> RVal {
        let method_scope = self.alloc_env(Some(inst_env));
        let super_bridge = self.make_variadic_bridge_closure(
            ".rook_ref_call_super",
            vec![
                RVal::Symbol(".self".to_owned()),
                RVal::scalar_str(owner_cls.to_owned()),
                RVal::scalar_str(mname.to_owned()),
            ],
            method_scope,
        );
        self.set_var(method_scope, "callSuper".to_owned(), super_bridge);
        self.reparent_closure_to_env(mfn, method_scope)
    }

    /// Locks binding `sym` inside `env_id` (`$lock(...)` post-initialization enforcement).
    ///
    /// # Arguments
    /// * `env_id` - Instance environment id.
    /// * `sym` - Field symbol name to lock.
    fn lock_single_binding_in_env(&mut self, env_id: u32, sym: &str) {
        let _ = usize::try_from(env_id)
            .ok()
            .and_then(|i| self.envs.get_mut(i))
            .map(|env| {
                let _ = env.locked_bindings.insert(sym.to_owned());
                if let Some(VarSlot::ActiveBinding { locked, .. }) = env.bindings.get_mut(sym) {
                    *locked = true;
                }
            });
    }

    /// Reads a field or bound method from a ReferenceClass instance (`obj$name`).
    ///
    /// # Arguments
    /// * `inst` - ReferenceClass [`RVal::S4`] instance.
    /// * `field_name` - Requested field or method name.
    ///
    /// # Returns
    /// Resolved field or method [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] if `field_name` is not a declared field or method on `inst`.
    pub fn eval_ref_class_dollar(&mut self, inst: &RVal, field_name: &str) -> FlowResult {
        let (cname, eid) = Self::extract_ref_instance_env(inst)?;
        // Keep newly added `$methods(...)` (including dynamic superclass additions!) synchronized lazily
        if !usize::try_from(eid)
            .ok()
            .and_then(|i| self.envs.get(i))
            .is_some_and(|e| e.bindings.contains_key(field_name))
            && let Some((owner_cls, mfn)) = self.lookup_inherited_ref_method(&cname, field_name)
        {
            let scoped = self.bind_ref_method_with_super(eid, &owner_cls, field_name, &mfn);
            self.set_var(eid, field_name.to_owned(), scoped);
        }
        let exists = usize::try_from(eid)
            .ok()
            .and_then(|i| self.envs.get(i))
            .is_some_and(|e| e.bindings.contains_key(field_name));
        if !exists {
            return Err(rt_err(format!(
                "'{field_name}' is not a valid field or method name for reference class \"{cname}\""
            ))
            .into());
        }
        Ok(EvalOutput::vis(self.lookup_var(eid, field_name, false)?))
    }

    /// Searches `class_name` and its `contains` ancestor `RefClassDef`s for `method_name`.
    ///
    /// # Arguments
    /// * `class_name` - Receiver `ReferenceClass` name.
    /// * `method_name` - Queried method name.
    ///
    /// # Returns
    /// `Some((defining_class, method_closure))` when defined directly or on a superclass.
    #[must_use]
    fn lookup_inherited_ref_method(
        &self,
        class_name: &str,
        method_name: &str,
    ) -> Option<(String, RVal)> {
        let mut queue = VecDeque::from([class_name.to_owned()]);
        let mut visited = BTreeSet::new();
        while let Some(cur) = queue.pop_front() {
            if !visited.insert(cur.clone()) {
                continue;
            }
            if let Some(rdef) = self.ref_classes.get(&cur) {
                if let Some(mfn) = rdef.direct_methods.get(method_name) {
                    return Some((cur, mfn.clone()));
                }
                for sup in &rdef.contains {
                    queue.push_back(sup.clone());
                }
            }
        }
        None
    }

    /// Assigns `rhs_val` into field `field_name` of `ReferenceClass` instance `inst` (`inst$field <- rhs`).
    ///
    /// Enforces declared field existence, `$lock(...)` read-only protection, field S4 type checks,
    /// and active-binding setters.
    ///
    /// # Arguments
    /// * `inst` - Target ReferenceClass [`RVal::S4`].
    /// * `field_name` - Field name.
    /// * `rhs_val` - Replacement [`RVal`].
    ///
    /// # Returns
    /// `Ok(())` once `inst`'s `.xData` environment is updated in place.
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] on undeclared field, locked field, type mismatch, or active-binding error.
    pub fn assign_ref_class_field(
        &mut self,
        inst: &RVal,
        field_name: &str,
        rhs_val: RVal,
    ) -> FlowResult<()> {
        let (cname, eid) = Self::extract_ref_instance_env(inst)?;
        let Some(spec) = self
            .ref_classes
            .get(&cname)
            .and_then(|r| r.fields.get(field_name).cloned())
        else {
            return Err(rt_err(format!(
                "'{field_name}' is not a field of reference class \"{cname}\""
            ))
            .into());
        };
        if let RefFieldSpec::TypedClass(ref req_cls) = spec
            && req_cls != "ANY"
            && !self.s4_value_matches_class(&rhs_val, req_cls)
        {
            return Err(rt_err(format!(
                "invalid replacement for field '{field_name}' in reference class '{cname}': expected '{req_cls}'"
            ))
            .into());
        }
        self.write_var_checked(eid, field_name.to_owned(), rhs_val)
    }

    /// Applies `initFields(...)` named field assignments onto a ReferenceClass instance.
    ///
    /// # Arguments
    /// * `inst` - Target ReferenceClass [`RVal::S4`].
    /// * `named_args` - `(optional_tag, RVal)` field initializers.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates undeclared field or field type errors.
    fn apply_ref_init_fields(
        &mut self,
        inst: &RVal,
        named_args: Vec<(Option<String>, RVal)>,
    ) -> FlowResult<()> {
        for (tag_opt, val) in named_args {
            let fname = tag_opt.ok_or_else(|| {
                rt_err("unnamed arguments are not allowed in default ReferenceClass initialization")
            })?;
            self.assign_ref_class_field(inst, &fname, val)?;
        }
        Ok(())
    }

    /// Evaluates built-in `envRefClass` instance methods (`.rook_refinst_op(.self, op, args_list)`):
    /// `$field`, `$initFields`, `$copy`, `$getRefClass`, `$getClass`, `$show`.
    ///
    /// # Arguments
    /// * `args` - `[.self, op, args_list]`.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// Instance method [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid field, locked binding, or copy errors.
    fn eval_refinst_op(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let inst = args.first().map_or(RVal::Null, |(_, v)| v.clone());
        let op = args
            .get(1)
            .and_then(|(_, v)| to_chr_vec(v).ok())
            .and_then(|v| v.first().cloned().flatten())
            .unwrap_or_default();
        let forwarded =
            Self::unpack_forwarded_list_args(args.get(2).map_or(&RVal::Null, |(_, v)| v));
        let (cname, src_eid) = Self::extract_ref_instance_env(&inst)?;
        let rdef = self.get_ref_class_def(&cname)?;

        match op.as_str() {
            "field" => {
                let fname = forwarded
                    .first()
                    .and_then(|(_, v)| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .ok_or_else(|| rt_err("missing field 'name' in $field()"))?;
                if let Some((_, new_val)) = forwarded.get(1) {
                    self.assign_ref_class_field(&inst, &fname, new_val.clone())?;
                    return Ok(EvalOutput::invis(new_val.clone()));
                }
                self.eval_ref_class_dollar(&inst, &fname)
            }
            "initFields" => {
                self.apply_ref_init_fields(&inst, forwarded)?;
                Ok(EvalOutput::invis(inst))
            }
            "copy" => {
                let shallow = forwarded
                    .first()
                    .map(|(_, v)| self.eval_scalar_cond(v))
                    .transpose()?
                    .unwrap_or(false);
                let fresh = self.instantiate_ref_class(&cname, Vec::new(), env_id)?;
                let dst_eid = Self::extract_ref_instance_env(&fresh).map_or(src_eid, |(_, e)| e);
                // Temporarily unlock destination bindings while copying field state, then re-lock
                let _ = usize::try_from(dst_eid)
                    .ok()
                    .and_then(|i| self.envs.get_mut(i))
                    .map(|d_env| d_env.locked_bindings.clear());
                for (fk, spec) in &rdef.fields {
                    if matches!(spec, RefFieldSpec::TypedClass(_)) {
                        let mut fv = self.lookup_var(src_eid, fk, false).unwrap_or(RVal::Null);
                        if !shallow
                            && let RVal::S4(ref sub_s4) = fv
                            && self.ref_classes.contains_key(&sub_s4.class_name)
                        {
                            fv = self
                                .eval_refinst_op(
                                    &[
                                        (None, fv),
                                        (None, RVal::scalar_str("copy".to_owned())),
                                        (None, RVal::Null),
                                    ],
                                    env_id,
                                )?
                                .value;
                        }
                        self.set_var(dst_eid, fk.clone(), fv);
                    }
                }
                for lf in &rdef.locked_fields {
                    self.lock_single_binding_in_env(dst_eid, lf);
                }
                Ok(EvalOutput::vis(fresh))
            }
            "getRefClass" => Ok(EvalOutput::vis(self.build_ref_generator_object(&cname))),
            "getClass" => {
                let rep = self
                    .build_class_representation(&cname, false)
                    .unwrap_or(RVal::Null);
                Ok(EvalOutput::vis(rep))
            }
            _ => {
                // `show()`
                let mut lines = vec![format!("Reference class object of class \"{cname}\"")];
                for fk in rdef.fields.keys() {
                    let fv = self.lookup_var(src_eid, fk, false)?;
                    lines.push(format!("Field \"{fk}\":\n{}", format_rval_for_print(&fv)));
                }
                self.emit_stdout_str(&format!("{}\n", lines.join("\n")));
                Ok(EvalOutput::invis(inst))
            }
        }
    }

    /// Evaluates `callSuper(...)` inside a `ReferenceClasses` method.
    ///
    /// Resolves the nearest ancestor class in `owner_cls`'s `contains` DAG that defines `method_name`
    /// (or falls back to `initFields(...)` when `method_name == "initialize"`).
    ///
    /// # Arguments
    /// * `args` - `[.self, owner_cls, method_name, args_list]`.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// Superclass method [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] when no superclass defines `method_name`.
    fn eval_ref_call_super(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let inst = args.first().map_or(RVal::Null, |(_, v)| v.clone());
        let owner_cls = args
            .get(1)
            .and_then(|(_, v)| to_chr_vec(v).ok())
            .and_then(|v| v.first().cloned().flatten())
            .unwrap_or_default();
        let mname = args
            .get(2)
            .and_then(|(_, v)| to_chr_vec(v).ok())
            .and_then(|v| v.first().cloned().flatten())
            .unwrap_or_default();
        let forwarded =
            Self::unpack_forwarded_list_args(args.get(3).map_or(&RVal::Null, |(_, v)| v));
        let (_, inst_eid) = Self::extract_ref_instance_env(&inst)?;

        // Breadth-first search starting from `owner_cls.contains` for the first ancestor defining `mname` directly
        let mut queue: VecDeque<String> = self
            .ref_classes
            .get(&owner_cls)
            .map_or_else(VecDeque::new, |odef| {
                odef.contains.iter().cloned().collect()
            });
        let mut visited = BTreeSet::new();
        while let Some(anc) = queue.pop_front() {
            if !visited.insert(anc.clone()) {
                continue;
            }
            if let Some((found_fn, next_sups)) = self.ref_classes.get(&anc).map(|adef| {
                (
                    adef.direct_methods.get(&mname).cloned(),
                    adef.contains.clone(),
                )
            }) {
                if let Some(sup_mfn) = found_fn {
                    let scoped = self.bind_ref_method_with_super(inst_eid, &anc, &mname, &sup_mfn);
                    return self.invoke_evaluated_callable(scoped, forwarded, env_id);
                }
                queue.extend(next_sups);
            }
        }

        if mname == "initialize" {
            self.apply_ref_init_fields(&inst, forwarded)?;
            return Ok(EvalOutput::invis(inst));
        }
        Err(rt_err(format!(
            "no superclass method '{mname}' found for callSuper() from class '{owner_cls}'"
        ))
        .into())
    }
}
