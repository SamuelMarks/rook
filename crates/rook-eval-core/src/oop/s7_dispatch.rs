// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! S4/S7 inheritance helpers, slot validation, and `standardGeneric` (`rook-eval-core::oop::s7_dispatch`).

use crate::core_types::{S4_ANY_DISTANCE, is_base_data_slot_class};
use crate::value::{AtomicStorage, ClosureVal, RVal};
use crate::vm::Vm;
use rook_core::RInteger;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Registered S4 formal class schema (`setClass`, `setClassUnion`, `setOldClass`).
#[derive(Debug, Clone)]
pub struct S4ClassDef {
    /// Class name.
    pub name: String,
    /// Declared direct slot `(slot_name, expected_class)` map.
    pub slots: BTreeMap<String, String>,
    /// Ordered direct superclasses (`contains`, excluding `"VIRTUAL"`).
    pub contains: Vec<String>,
    /// Whether this class is virtual (`contains = "VIRTUAL"`, `setClassUnion`, or empty abstract `setClass`).
    pub is_virtual: bool,
    /// Explicit class-union member class names (`setClassUnion(name, members)`).
    pub union_members: Vec<String>,
    /// Direct prototype `(slot_name -> default_rval)` map (`prototype(...)`).
    pub prototype: BTreeMap<String, RVal>,
    /// Optional validity checker closure (`setValidity(Class, method)`).
    pub validity: Option<RVal>,
    /// Whether redefinition via `setClass` is forbidden (`sealed = TRUE`).
    pub sealed: bool,
    /// Whether registered via `setOldClass` bridging an S3 class hierarchy into S4.
    pub is_old_class: bool,
}

/// Registered S4 method entry (`setMethod`).
#[derive(Debug, Clone)]
pub struct S4MethodDef {
    /// Parameter class constraints in generic formal order.
    pub signature: Vec<String>,
    /// Method closure [`RVal`].
    pub method_fn: RVal,
}

/// Registered S4 generic metadata (`setGeneric`).
#[derive(Debug, Clone)]
pub struct S4GenericDef {
    /// Ordered formal parameter names used for multiple dispatch.
    pub param_names: Vec<String>,
    /// Registered methods for this generic.
    pub methods: Vec<S4MethodDef>,
    /// Optional fallback default callable when promoting an existing closure or builtin to an S4 generic.
    pub default_fn: Option<RVal>,
}

/// Extracts the generic name when `cl` is a 1-parameter S4 generic `function(x) standardGeneric("<generic>")`.
///
/// # Arguments
/// * `cl` - Candidate [`ClosureVal`].
///
/// # Returns
/// `Some(generic_name)` when `cl` is a 1-parameter `standardGeneric` dispatcher, else `None`.
#[must_use]
pub fn extract_s4_generic_name(cl: &ClosureVal) -> Option<&str> {
    let [p0] = cl.params.as_slice() else {
        return None;
    };
    if p0.is_dots || p0.default_expr.is_some() {
        return None;
    }
    let body = if let RVal::Call(outer) = &cl.body
        && matches!(&outer.head, RVal::Symbol(s) if s == "{")
    {
        let [(_, only)] = outer.args.as_slice() else {
            return None;
        };
        only
    } else {
        &cl.body
    };
    let RVal::Call(lc) = body else {
        return None;
    };
    if !matches!(&lc.head, RVal::Symbol(s) if s == "standardGeneric") {
        return None;
    }
    let [(None, RVal::Atomic(vb))] = lc.args.as_slice() else {
        return None;
    };
    let AtomicStorage::Character(chrs) = &vb.storage else {
        return None;
    };
    let [Some(gen_name)] = chrs.as_slice() else {
        return None;
    };
    Some(gen_name.as_str())
}

impl Vm {
    /// Evaluates `inherits(x, what, which = FALSE)` across S3 class vectors and S4/S7 `contains` hierarchies.
    ///
    /// # Arguments
    /// * `val` - Object [`RVal`].
    /// * `what` - Target class names.
    /// * `which` - When `true`, returns 1-based match positions (`0L` for unmatched).
    ///
    /// # Returns
    /// Scalar `logical` (`which == false`) or `integer` vector (`which == true`).
    #[must_use]
    pub fn eval_inherits(&self, val: &RVal, what: &[Option<String>], which: bool) -> RVal {
        let classes = self.class_of(val);
        if which {
            let positions: Vec<RInteger> = what
                .iter()
                .map(|w_opt| {
                    let pos = w_opt.as_deref().and_then(|w| {
                        classes
                            .iter()
                            .position(|c| c == w)
                            .map(|p| p.saturating_add(1))
                            .or_else(|| {
                                if let RVal::S4(s4) = val {
                                    self.s4_inheritance_distance(&s4.class_name, w)
                                        .map(|d| d.saturating_add(1))
                                } else {
                                    None
                                }
                            })
                    });
                    RInteger::from_finite_i32(i32::try_from(pos.unwrap_or(0)).unwrap_or(0))
                        .unwrap_or(RInteger::ZERO)
                })
                .collect();
            return RVal::int_vec(positions);
        }
        let matched = what.iter().flatten().any(|w| {
            classes.iter().any(|c| c == w)
                || matches!(val, RVal::S4(s4) if self.s4_inheritance_distance(&s4.class_name, w).is_some())
        });
        RVal::scalar_bool(matched)
    }

    /// Computes S4 inheritance distance (`0` exact, `S4_ANY_DISTANCE` for `"ANY"`, `1+` via `contains` BFS).
    ///
    /// # Arguments
    /// * `actual_cls` - Concrete or implicit class name of argument.
    /// * `formal_cls` - Required formal parameter class name.
    ///
    /// # Returns
    /// `Some(distance)` when `actual_cls` is-a `formal_cls`, otherwise `None`.
    #[must_use]
    pub fn s4_inheritance_distance(&self, actual_cls: &str, formal_cls: &str) -> Option<usize> {
        if actual_cls == formal_cls {
            return Some(0);
        }
        if formal_cls == "ANY" {
            return Some(S4_ANY_DISTANCE);
        }
        let mut visited = BTreeSet::new();
        let mut queue = VecDeque::new();
        queue.push_back((actual_cls.to_owned(), 0_usize));
        while let Some((cur, dist)) = queue.pop_front() {
            if !visited.insert(cur.clone()) {
                continue;
            }
            let next_d = dist.saturating_add(1);
            if cur == "integer" {
                if formal_cls == "numeric" || formal_cls == "vector" {
                    return Some(next_d);
                }
                queue.push_back(("numeric".to_owned(), next_d));
                queue.push_back(("vector".to_owned(), next_d));
            } else if is_base_data_slot_class(&cur) {
                if formal_cls == "vector" {
                    return Some(next_d);
                }
                queue.push_back(("vector".to_owned(), next_d));
            }
            if let Some(def) = self.s4_classes.get(&cur) {
                for sup in &def.contains {
                    if sup == formal_cls {
                        return Some(next_d);
                    }
                    queue.push_back((sup.clone(), next_d));
                }
            }
            for (uname, udef) in &self.s4_classes {
                if !udef.union_members.is_empty() && udef.union_members.iter().any(|m| m == &cur) {
                    if uname == formal_cls {
                        return Some(next_d);
                    }
                    queue.push_back((uname.clone(), next_d));
                }
            }
        }
        None
    }

    /// Collects all inherited S4 slot declarations `(slot_name -> expected_class)` for `class_name`.
    ///
    /// # Arguments
    /// * `class_name` - Registered S4 class name.
    ///
    /// # Returns
    /// Combined slot map (`None` if `class_name` is unregistered).
    #[must_use]
    pub fn s4_all_slots(&self, class_name: &str) -> Option<BTreeMap<String, String>> {
        let def = self.s4_classes.get(class_name)?;
        let mut combined = BTreeMap::new();
        for sup in &def.contains {
            if is_base_data_slot_class(sup) {
                combined.insert(".Data".to_owned(), sup.clone());
            } else if let Some(parent_slots) = self.s4_all_slots(sup) {
                combined.extend(parent_slots);
            }
        }
        for (k, v) in &def.slots {
            combined.insert(k.clone(), v.clone());
        }
        Some(combined)
    }

    /// Validates that `val` conforms to expected S4 slot class `expected_cls` (`@` / `@<-` check).
    ///
    /// # Arguments
    /// * `val` - Candidate slot value.
    /// * `expected_cls` - Declared slot class name.
    ///
    /// # Returns
    /// `true` iff `val` satisfies `is(val, expected_cls)`.
    #[must_use]
    pub fn s4_value_matches_class(&self, val: &RVal, expected_cls: &str) -> bool {
        let classes = self.class_of(val);
        classes
            .iter()
            .any(|c| self.s4_inheritance_distance(c, expected_cls).is_some())
    }

    /// Resolves the best-matching S4 method for a 1-arg `standardGeneric` without frame allocation.
    ///
    /// # Arguments
    /// * `generic_name` - Registered S4 generic name.
    /// * `recv` - Evaluated single argument [`RVal`].
    ///
    /// # Returns
    /// `Some(method_fn)` when `generic_name` is a 1-parameter S4 generic with a matching method.
    #[must_use]
    pub fn resolve_single_arg_s4_method(&self, generic_name: &str, recv: &RVal) -> Option<RVal> {
        let gen_def = self.s4_generics.get(generic_name)?;
        if gen_def.param_names.len() != 1 {
            return None;
        }
        let actual_classes = self.class_of(recv);
        let mut best_score: Option<usize> = None;
        let mut best_fn: Option<RVal> = None;
        for m in &gen_def.methods {
            let [req_cls] = m.signature.as_slice() else {
                continue;
            };
            if let Some(d) = actual_classes
                .iter()
                .filter_map(|ac| self.s4_inheritance_distance(ac, req_cls))
                .min()
                && best_score.is_none_or(|cur| d < cur)
            {
                best_score = Some(d);
                best_fn = Some(m.method_fn.clone());
            }
        }
        best_fn
    }
}
